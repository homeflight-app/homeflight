//! What the system downloads: the chunks still missing of a transfer that is parked here.

use super::{
    Context, Core, Error, Head, HttpRequest, Id16, Instant, Outcome, PARTIAL_DIR, Received, State,
    Store, Transfers, chunk_path, create_private_dir_all, download_path, free, fs, guardian,
    next_staged, parked, permissions, receive, replace, small, state,
};

impl Core {
    /// The `GET`s of the chunks still missing of a transfer whose head is parked here.
    pub(super) fn gets(&self, state: &State, tid: Id16) -> Result<Vec<HttpRequest>, Error> {
        let Some(relay) = state.relay.as_ref() else {
            return Ok(Vec::new());
        };
        let keys = hf_crypto::keys::MailboxKey::from_seed(&state::seed(&state.mailbox)?);
        self.with_context(state, |ctx| {
            let dir = ctx.parked_in(&tid);
            let (Some(bytes), Some(done)) =
                (parked::read_head(dir, &tid)?, parked::read_next(dir, &tid)?)
            else {
                return Ok(Vec::new());
            };
            let head = Head::receive(&bytes)?;
            let sender = receive::open_head(&head, ctx)?.manifest().sender;
            let Some((_, token)) = ctx.tokens.iter().find(|(id, _)| *id == sender) else {
                return Ok(Vec::new());
            };
            create_private_dir_all(&dir.join(PARTIAL_DIR))?;
            let mut requests = Vec::new();
            for n in done + 1..=head.header.chunk_count {
                let path = chunk_path(dir, tid, n);
                // One that waits for an earlier chunk; the next expected is asked for in any case.
                if n > done + 1 && path.exists() {
                    continue;
                }
                let get = hf_transport_relay::described_get(
                    &relay.url,
                    &keys,
                    (tid, n),
                    token,
                    state::now(),
                );
                requests.push(HttpRequest {
                    n,
                    method: "GET".into(),
                    url: get.url,
                    headers: get.headers,
                    body_file: None,
                    download_to: Some(download_path(dir, tid, n)),
                });
            }
            Ok(requests)
        })
    }

    pub(super) fn downloaded(&self, tid: Id16, n: u64, success: bool) {
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        let _ = self.with_context(&state, |ctx| {
            let dir = ctx.parked_in(&tid);
            let path = download_path(dir, tid, n);
            if !success {
                // What is there is an error's body, or half a chunk.
                let _ = fs::remove_file(path);
                return Ok(());
            }
            // Not there when it is told twice, or was asked for by a version that wrote it in place.
            let _ = replace(&path, &chunk_path(dir, tid, n));
            let extension = small::busy(&self.inner.options.home);
            let Some(_turn) = self.inner.os.receive.try_lock().ok().filter(|_| !extension) else {
                self.inner.os.staged.notify_one();
                return Ok(());
            };
            self.apply(&state, ctx)
        });
    }

    /// Runs what was downloaded through the normal receiving, with no receive loop. The `ack` is not
    /// sent from here: the sender asks again and the loop answers.
    fn apply(&self, state: &State, ctx: &Context<'_>) -> Result<(), Error> {
        let home = &self.inner.options.home;
        let mut transfers = Transfers::new(Received::open(home, state::now())?);
        while let Some(object) = next_staged(ctx) {
            if let Ok(Outcome::Done(names, bytes)) = transfers.serve(&object, ctx, Instant::now()) {
                for done in transfers.received.take_fresh() {
                    receive::filed(self, state, names.clone(), bytes, &done);
                }
            }
        }
        Ok(())
    }

    /// [`Context`] as the receive loop builds it.
    pub(super) fn with_context<T>(
        &self,
        state: &State,
        run: impl FnOnce(&Context<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let prekeys = state::prekey_ring(state)?;
        let tokens = receive::tokens_of(state);
        run(&Context {
            prekeys: &prekeys,
            own: state::device_id_of(state)?,
            tokens: &tokens,
            dir: &self.inner.options.inbox,
            mount: self.inner.mount.as_deref(),
            folders: &state.folders,
            free: &free,
            guardians: &guardian::guardians_of(state),
            people: &permissions::people(state, &self.inner.options.inbox),
            waiting: &self.waiting_dir(),
        })
    }
}
