//! What a file manager puts in the clipboard, read as paths.
#![cfg(unix)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use homeflight_lib::commands::copied::{listed, names};

#[test]
fn both_kinds_of_list_are_read() {
    let wanted = ["/home/me/a b.jpg", "/home/me/ñ#1.txt"].map(PathBuf::from);
    let uris = b"# a comment\r\nfile:///home/me/a%20b.jpg\r\nfile:///home/me/%C3%B1%231.txt\r\n";
    assert_eq!(listed(uris), wanted);
    for what in ["copy", "cut"] {
        let gnome = format!("{what}\nfile:///home/me/a%20b.jpg\nfile:///home/me/%C3%B1%231.txt\0");
        assert_eq!(listed(gnome.as_bytes()), wanted);
    }
}

#[test]
fn a_list_that_is_not_all_files_of_here_gives_none() {
    let none: [&[u8]; 6] = [
        b"",
        b"copy",
        b"https://example.com/a",
        b"file:///home/me/a.txt\r\nsftp://nas/b.txt",
        b"file://nas/share/a.txt",
        b"/home/me/a.txt",
    ];
    for list in none {
        assert_eq!(listed(list), Vec::<PathBuf>::new());
    }
}

#[test]
fn a_name_the_page_cannot_hold_gives_none() {
    let odd = listed(b"file:///home/me/a.txt\nfile:///home/me/%FF.txt");
    assert_eq!(odd[1], Path::new(OsStr::from_bytes(b"/home/me/\xff.txt")));
    assert_eq!(names(odd), Vec::<String>::new());
    assert_eq!(names(vec!["/home/me/a.txt".into()]), ["/home/me/a.txt"]);
}
