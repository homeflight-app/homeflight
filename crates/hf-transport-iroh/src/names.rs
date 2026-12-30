//! Who resolves the names iroh asks for (that of our relay): the system, with `getaddrinfo`, as for every other
//! program. Its private DNS, VPN and rules hold, and no list of name servers is read. iroh's own resolver would
//! ask Cloudflare, Google and Quad9 when the system's servers fail, and tell a third party who uses this.

use std::collections::HashMap;
use std::fmt;
use std::future::ready;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::sync::{Arc, Mutex, PoisonError};

use iroh::dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData};
use n0_error::{anyerr, e};
use n0_future::boxed::BoxFuture;
use tokio::sync::watch;

/// The addresses of a name; `None` when the system found none.
type Found = Option<Vec<IpAddr>>;
type Ask = dyn Fn(&str) -> Found + Send + Sync;

/// The system's resolver. iroh gives each lookup its own limit of time.
pub(crate) fn system() -> DnsResolver {
    DnsResolver::custom(Names::new(Arc::new(|host| {
        let found = (host, 0).to_socket_addrs().ok()?;
        Some(found.map(|addr| addr.ip()).collect())
    })))
}

/// A question on its way, and how many resets there had been when it left.
struct Asked {
    resets: u64,
    /// Holds `None` until the answer comes.
    answer: watch::Receiver<Option<Found>>,
}

/// A question blocks a thread and cannot be called back: there is one at a time for each name, and whoever asks
/// meanwhile waits for the same answer, for as long as their own limit lets them.
#[derive(Clone)]
struct Names {
    ask: Arc<Ask>,
    asked: Arc<Mutex<HashMap<String, Asked>>>,
    resets: u64,
}

impl fmt::Debug for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Names(getaddrinfo)")
    }
}

impl Names {
    fn new(ask: Arc<Ask>) -> Self {
        Names {
            ask,
            asked: Arc::default(),
            resets: 0,
        }
    }

    /// The question on its way for `host`, or a new one.
    fn question(&self, host: &str) -> (u64, watch::Receiver<Option<Found>>) {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        // One whose thread died without an answer is asked again.
        if let Some(on_way) = asked.get(host).filter(|a| a.answer.has_changed().is_ok()) {
            return (on_way.resets, on_way.answer.clone());
        }
        let (tell, answer) = watch::channel(None);
        let resets = self.resets;
        let entry = Asked {
            resets,
            answer: answer.clone(),
        };
        asked.insert(host.to_owned(), entry);
        let (names, host) = (self.clone(), host.to_owned());
        tokio::task::spawn_blocking(move || {
            let found = (names.ask)(&host);
            let mut asked = names.asked.lock().unwrap_or_else(PoisonError::into_inner);
            asked.remove(&host);
            tell.send_replace(Some(found));
        });
        (resets, answer)
    }

    async fn find(self, host: String) -> Result<Vec<IpAddr>, DnsError> {
        loop {
            let (resets, mut answer) = self.question(&host);
            let found = answer.wait_for(Option::is_some).await;
            if let Some(found) = found.ok().and_then(|found| found.clone().flatten()) {
                return Ok(found);
            }
            // A failure from before the network changed says nothing of now.
            if resets >= self.resets {
                return Err(e!(DnsError::NoResponse));
            }
        }
    }

    /// The addresses of one family.
    fn only<T: Send + 'static>(
        &self,
        host: String,
        family: fn(IpAddr) -> Option<T>,
    ) -> BoxFuture<Result<BoxIter<T>, DnsError>> {
        let found = self.clone().find(host);
        Box::pin(async move {
            let found = found.await?.into_iter().filter_map(family);
            Ok(Box::new(found) as BoxIter<T>)
        })
    }
}

impl Resolver for Names {
    fn lookup_ipv4(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv4Addr>, DnsError>> {
        self.only(host, |ip| match ip {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
    }

    fn lookup_ipv6(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv6Addr>, DnsError>> {
        self.only(host, |ip| match ip {
            IpAddr::V6(ip) => Some(ip),
            IpAddr::V4(_) => None,
        })
    }

    /// Nothing of ours is looked up this way.
    fn lookup_txt(&self, _: String) -> BoxFuture<Result<BoxIter<TxtRecordData>, DnsError>> {
        Box::pin(ready(Err(anyerr!("TXT is not supported").into())))
    }

    /// The only cache is the system's.
    fn clear_cache(&self) {}

    fn reset(&self) -> Box<dyn Resolver> {
        let mut names = self.clone();
        names.resets += 1;
        Box::new(names)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    use tokio::time::sleep;

    use super::*;

    const HOST: &str = "relay.homeflight.test";
    const LIMIT: Duration = Duration::from_millis(300);

    #[tokio::test]
    async fn the_system_answers_and_txt_is_refused() {
        let names = system();
        let found = names.lookup_ipv4_ipv6("localhost", LIMIT * 10).await;
        assert!(found.unwrap().all(|ip| ip.is_loopback()));
        assert!(names.lookup_txt("localhost", LIMIT).await.is_err());
    }

    /// The system hangs, as a phone does with a program it keeps off the network, and then says no.
    #[tokio::test]
    async fn a_hung_question_is_one_thread_and_its_failure_is_asked_again() {
        let count = Arc::new(AtomicUsize::new(0));
        let asked = Arc::clone(&count);
        let names = DnsResolver::custom(Names::new(Arc::new(move |_| {
            if asked.fetch_add(1, SeqCst) == 0 {
                std::thread::sleep(LIMIT * 4);
                return None;
            }
            Some(vec![Ipv4Addr::LOCALHOST.into()])
        })));
        let start = Instant::now();
        assert!(names.lookup_ipv4_ipv6(HOST, LIMIT).await.is_err());
        assert!(start.elapsed() < LIMIT * 2);
        let later = names.clone();
        let later = tokio::spawn(async move {
            let found = later.lookup_ipv4(HOST, LIMIT * 20).await;
            found.unwrap().count()
        });
        for _ in 0..10 {
            sleep(LIMIT / 30).await;
            names.reset();
        }
        assert_eq!(count.load(SeqCst), 1);
        assert_eq!(later.await.unwrap(), 1);
        assert_eq!(count.load(SeqCst), 2);
    }

    /// Run by hand, in a network of its own whose only name server is dead.
    #[tokio::test]
    #[ignore = "needs a dead name server"]
    async fn with_a_dead_server_it_ends_in_time() {
        let start = Instant::now();
        let found = system().lookup_ipv4_ipv6(HOST, LIMIT * 10).await;
        assert!(found.is_err());
        assert!(start.elapsed() < LIMIT * 12);
    }
}
