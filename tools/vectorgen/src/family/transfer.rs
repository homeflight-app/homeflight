//! Vectors: transfer.

use crate::prelude::*;

pub struct Transfer {
    pub body: Vec<u8>,
    pub chunk1: Vec<u8>,
    pub expires: u64,
    pub file1: Vec<u8>,
    pub file2: Vec<u8>,
    pub files: Vec<C>,
    pub folder: [u8; 16],
    pub head1: Vec<u8>,
    pub header: C,
    pub l: u64,
    pub manifest: C,
    pub padded: u64,
    pub sm: Signed,
    pub sm_age: Vec<u8>,
    pub sm_pt: Vec<u8>,
    pub tid: [u8; 16],
}

pub fn run(g: &Gen, init: &super::init::Init) -> Transfer {
    let b1_created = init.b1_created;
    let dev_b = init.dev_b;
    let id_a = init.id_a.clone();
    let pq_b1 = &init.pq_b1;
    let tok_ba = init.tok_ba;
    // ===== Manifest, chunks, envelope header: one kind-1 transfer from A to B =====
    let tid = rnd16("transfer 1");
    let folder = rnd16("folder 1");
    let file1 = b"Hello, world\n".to_vec();
    let file2: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
    let l = (file1.len() + file2.len()) as u64;
    let padded = padme(l);
    let mut body = [file1.clone(), file2.clone()].concat();
    body.resize(usize::try_from(padded).must(), 0);
    let chunk1 = g.seal("chunk-1", pq_b1, &body);

    let entries = vec![
        fe("hello.txt", &file1, "text/plain", NOW - 3600),
        fe("data.bin", &file2, "application/octet-stream", NOW - 7200),
    ];
    let expires = NOW + 3 * DAY;
    let manifest = m(vec![
        (1, b(&tid)),
        (2, u(1)),
        (3, b(&pk(&id_a))),
        (4, b(&dev_b)),
        (5, u(NOW)),
        (6, u(expires)),
        (7, u(0)),
        (8, u(b1_created)),
        (9, b(&folder)),
        (10, C::A(entries.clone())),
        (11, u(16 * MIB)),
        (12, C::A(vec![b(&hash(&chunk1))])),
        (13, u(padded)),
    ]);
    let sm = Signed::new(&id_a, "homeflight/v1/manifest", &manifest);
    let sm_pt = pad(&sm.enc);
    let sm_age = g.seal("manifest-1", pq_b1, &sm_pt);
    let header = header_map(&tid, padded, b1_created, &tag(&tok_ba, &tid));
    let head1 = m(vec![(1, header.clone()), (2, b(&sm_age))]).enc();

    Transfer {
        body,
        chunk1,
        expires,
        file1,
        file2,
        files: entries,
        folder,
        head1,
        header,
        l,
        manifest,
        padded,
        sm,
        sm_age,
        sm_pt,
        tid,
    }
}

fn header_map(tid: &[u8; 16], padded: u64, created: u64, sender_tag: &[u8; 32]) -> C {
    m(vec![
        (1, u(1)),
        (2, b(tid)),
        (3, u(padded)),
        (4, u(created)),
        (5, u(1)),
        (6, b(sender_tag)),
    ])
}
