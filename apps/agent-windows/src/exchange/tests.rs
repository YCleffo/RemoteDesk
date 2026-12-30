use super::storage::{Folder, ROOT, Staging, io_code, revision, validate};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

// Windows runners can expose TEMP with an 8.3 alias (RUNNER~1). Give the
// fixture the same long drive path as USERPROFILE. No shared child is resolved.
pub(super) fn fixture_profile(dir: &Path) -> PathBuf {
    let resolved = dir.canonicalize().unwrap();
    let path = resolved.to_str().unwrap();
    let drive_path = path.strip_prefix(r"\\?\").unwrap_or(path);
    assert_eq!(drive_path.as_bytes().get(1), Some(&b':'));
    PathBuf::from(drive_path)
}

pub struct Sandbox(pub PathBuf);
impl Sandbox {
    pub fn new() -> Self {
        let mut token = [0u8; 16];
        getrandom::fill(&mut token).unwrap();
        let path = std::env::temp_dir().join(format!(
            "remotedesk-files-{:032x}",
            u128::from_le_bytes(token)
        ));
        fs::create_dir(&path).unwrap();
        Self(fixture_profile(&path))
    }
    fn folder(&self) -> Folder {
        Folder::open(&self.0, &[], true, false, || true).unwrap()
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(ROOT).join(name)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let resolved = self.0.canonicalize().unwrap();
        assert_eq!(
            resolved.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            resolved
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("remotedesk-files-")
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}

#[test]
fn reject_non_components_internal_paths_and_windows_devices() {
    for name in [
        "",
        ".",
        "..",
        "COM1",
        "LPT³.txt",
        "AUX .dat",
        "nul",
        "conin$",
        "x:",
        "x:y",
        "x.",
        "a ",
        "foo/bar",
        r"..\x",
        r"\\?\C:",
        ".RemoteDesk-part-a",
        "a\u{202e}txt",
        "a\u{0001}",
        "a?",
    ] {
        assert!(validate(&[name.to_owned()]).is_err(), "{name}");
    }
    assert!(validate(&["Кириллица ①.txt".to_owned()]).is_ok());
    assert!(validate(&vec!["x".to_owned(); 17]).is_err());
    assert_eq!(io_code(std::io::Error::from_raw_os_error(112)), "disk_full");
}

#[test]
fn staging_is_checked_and_removed_on_cancel_or_lease_loss() {
    let dir = Sandbox::new();
    assert!(matches!(
        Folder::open(&dir.0, &[], false, false, || true),
        Err("root_missing")
    ));
    let mut temp = Staging::new(dir.folder(), "Тест.txt", None, || true).unwrap();
    temp.file.write_all(b"cancel").unwrap();
    assert!(dir.folder().list(0, || true).unwrap().entries.is_empty());
    drop(temp);
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
    let temp = Staging::new(dir.folder(), "Тест.txt", None, || true).unwrap();
    assert_eq!(temp.commit(|| false), Err("denied"));
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
    let mut temp = Staging::new(dir.folder(), "Тест.txt", None, || true).unwrap();
    temp.file.write_all(b"hello").unwrap();
    temp.commit(|| true).unwrap();
    assert_eq!(fs::read(dir.file("Тест.txt")).unwrap(), b"hello");
    let listed = dir.folder().list(0, || true).unwrap();
    assert_eq!(listed.entries[0].name, "Тест.txt");
    assert_eq!(listed.entries[0].size, 5);
    let source = dir.folder().source("Тест.txt").unwrap();
    assert_eq!(revision(&source).unwrap().1, listed.entries[0].version);
    assert!(fs::write(dir.file("Тест.txt"), b"changed").is_err());
}

#[test]
fn never_overwrite_a_racing_creator_or_a_changed_revision() {
    let dir = Sandbox::new();
    let temp = Staging::new(dir.folder(), "sample", None, || true).unwrap();
    fs::write(dir.file("sample"), b"first").unwrap();
    assert_eq!(temp.commit(|| true), Err("conflict"));
    assert!(matches!(
        Staging::new(dir.folder(), "SAMPLE", None, || true),
        Err("conflict")
    ));
    let version = dir
        .folder()
        .list(0, || true)
        .unwrap()
        .entries
        .remove(0)
        .version;
    let temp = Staging::new(dir.folder(), "sample", Some(version), || true).unwrap();
    fs::write(dir.file("sample"), b"second").unwrap();
    assert_eq!(temp.commit(|| true), Err("changed"));
    assert_eq!(fs::read(dir.file("sample")).unwrap(), b"second");
    let version = dir
        .folder()
        .list(0, || true)
        .unwrap()
        .entries
        .remove(0)
        .version;
    let mut temp = Staging::new(dir.folder(), "sample", Some(version), || true).unwrap();
    temp.file.write_all(b"third").unwrap();
    temp.commit(|| true).unwrap();
    assert_eq!(fs::read(dir.file("sample")).unwrap(), b"third");
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 1);
}

#[test]
fn rejects_multiple_hard_links_and_holds_the_parent_until_publication() {
    let dir = Sandbox::new();
    let nested = Folder::open(&dir.0, &["nested".to_owned()], true, true, || true).unwrap();
    let temp = Staging::new(nested, "test", None, || true).unwrap();
    assert!(fs::rename(dir.file("nested"), dir.file("other")).is_err());
    drop(temp);
    fs::rename(dir.file("nested"), dir.file("other")).unwrap();
    let outside = dir.0.join("outside");
    fs::write(&outside, b"not shared").unwrap();
    fs::hard_link(&outside, dir.file("link")).unwrap();
    assert!(matches!(dir.folder().source("link"), Err("unsafe_path")));
    assert!(matches!(
        Staging::new(dir.folder(), "link", None, || true),
        Err("unsafe_path")
    ));
}

use super::{CHUNK, Command, Session};
use crate::desktop_host::DataRights;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ID: &str = "00000000-0000-4000-8000-000000000001";
fn file_permissions() -> DataRights {
    DataRights {
        list: true,
        read: true,
        write: true,
        folders: true,
        ..DataRights::default()
    }
}
fn request(session: &mut Session, command: Value, bytes: &[u8]) -> Value {
    let mut wire = serde_json::to_vec(&json!({"id":1,"command":command})).unwrap();
    wire.push(b'\n');
    wire.extend(bytes);
    let response = session.packet(&wire, || true).expect("valid request");
    serde_json::from_slice(response.split(|b| *b == b'\n').next().unwrap()).unwrap()
}
fn upload(size: usize) -> Value {
    json!({"op":"upload","transfer":ID,"source":"v1","size":size,"path":["file.bin"]})
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn direction_limits_integrity_and_lease_loss_are_enforced_on_host() {
    let dir = Sandbox::new();
    let mut session = Session::new(DataRights::default(), dir.0.clone());
    for command in [
        upload(4),
        json!({"op":"list","path":[],"offset":0}),
        json!({"op":"download","path":["file.bin"],"transfer":ID,"source":"v1"}),
        json!({"op":"mkdir","path":["dir"]}),
    ] {
        assert_eq!(request(&mut session, command, &[])["error"], "denied");
    }
    session.rights = DataRights {
        list: true,
        write: true,
        ..DataRights::default()
    };
    assert_eq!(request(&mut session, upload(4), &[])["ok"]["size"], 4);
    assert_eq!(
        request(
            &mut session,
            json!({"op":"read","transfer":ID,"offset":0}),
            &[]
        )["error"],
        "denied"
    );
    assert_eq!(
        request(
            &mut session,
            json!({"op":"write","transfer":ID,"offset":1}),
            b"test"
        )["error"],
        "offset"
    );
    assert_eq!(
        request(
            &mut session,
            json!({"op":"write","transfer":ID,"offset":0}),
            b"test"
        )["ok"]["offset"],
        4
    );
    assert_eq!(
        request(
            &mut session,
            json!({"op":"finish","transfer":ID,"digest":digest(b"fail")}),
            &[]
        )["error"],
        "integrity"
    );
    assert!(!dir.file("file.bin").exists());
    assert!(request(&mut session, upload(4), &[])["ok"].is_object());
    assert_eq!(
        session.execute(
            Command::Write {
                transfer: ID.into(),
                offset: 0
            },
            b"test",
            || false
        ),
        Err("denied")
    );
    drop(session);
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
}

#[test]
fn resume_requires_correct_source_and_checkpoint_and_discards_unconfirmed_bytes() {
    let dir = Sandbox::new();
    let mut session = Session::new(file_permissions(), dir.0.clone());
    let bytes = vec![11u8; CHUNK * 2];
    assert!(request(&mut session, upload(bytes.len()), &[])["ok"].is_object());
    let write = |offset| json!({"op":"write","transfer":ID,"offset":offset});
    for i in 0..2 {
        assert_eq!(
            request(&mut session, write(i * CHUNK), &bytes[..CHUNK])["ok"]["offset"],
            (i + 1) * CHUNK
        );
    }
    session.suspended();
    assert_eq!(
        request(&mut session, write(CHUNK), &bytes[..CHUNK])["error"],
        "resume_required"
    );
    let resume = |source: &str, digest: String| json!({"op":"resume","transfer":ID,"source":source,"offset":CHUNK,"digest":digest});
    assert_eq!(
        request(&mut session, resume("v2", digest(&bytes[..CHUNK])), &[])["error"],
        "changed"
    );
    assert_eq!(
        request(&mut session, resume("v1", digest(&[])), &[])["error"],
        "integrity"
    );
    assert_eq!(
        request(&mut session, resume("v1", digest(&bytes[..CHUNK])), &[])["ok"]["offset"],
        CHUNK
    );
    assert_eq!(
        request(&mut session, write(CHUNK), &bytes[..CHUNK])["ok"]["offset"],
        2 * CHUNK
    );
    let finish = json!({"op":"finish","transfer":ID,"digest":digest(&bytes)});
    assert_eq!(
        request(&mut session, finish.clone(), &[])["ok"]["size"],
        bytes.len()
    );
    assert_eq!(fs::read(dir.file("file.bin")).unwrap(), bytes);
    let version = dir
        .folder()
        .list(0, || true)
        .unwrap()
        .entries
        .remove(0)
        .version;
    assert_eq!(
        request(
            &mut session,
            json!({"op":"download","transfer":ID,"source":version,"path":["file.bin"]}),
            &[]
        )["ok"]["size"],
        bytes.len()
    );
    for offset in [0, CHUNK] {
        let (_, data) = session
            .execute(
                Command::Read {
                    transfer: ID.into(),
                    offset: offset as u64,
                },
                &[],
                || true,
            )
            .unwrap();
        assert_eq!(data, bytes[offset..offset + CHUNK]);
    }
    assert_eq!(
        request(&mut session, finish, &[])["ok"]["digest"],
        digest(&bytes)
    );
}

#[test]
fn cancel_and_bad_packets_leave_no_staging_file() {
    let dir = Sandbox::new();
    let mut session = Session::new(file_permissions(), dir.0.clone());
    assert!(session.packet(&[0u8; 16385], || true).is_none());
    assert!(
        session
            .packet(
                br#"{"id":1,"command":{"op":"list","path":[],"offset":0,"unexpected":1}}
"#,
                || true
            )
            .is_none()
    );
    assert_eq!(request(&mut session, upload(1), &[])["ok"]["size"], 1);
    assert!(request(&mut session, json!({"op":"cancel","transfer":ID}), &[])["ok"].is_object());
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
    assert_eq!(request(&mut session, upload(0), &[])["ok"]["size"], 0);
    assert_eq!(
        request(
            &mut session,
            json!({"op":"finish","transfer":ID,"digest":digest(&[])}),
            &[]
        )["ok"]["size"],
        0
    );
    assert!(dir.file("file.bin").exists());
}

#[test]
fn junction_is_not_listed_or_followed_for_upload_or_download() {
    use std::os::windows::process::CommandExt;
    let dir = Sandbox::new();
    let root = dir.folder();
    let outside = dir.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sample"), b"unshared").unwrap();

    // Both directories are private test fixtures. mklink /J is available to
    // an ordinary Windows user on NTFS, without symlink or elevation privileges.
    let status = std::process::Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe"),
    )
    .current_dir(dir.file(""))
    .args(["/d", "/c", "mklink", "/J", "junction", r"..\outside"])
    .creation_flags(0x08000000)
    .output()
    .unwrap()
    .status;
    assert!(status.success());
    assert_eq!(fs::read(dir.file(r"junction\sample")).unwrap(), b"unshared");
    assert!(root.list(0, || true).unwrap().entries.is_empty());
    for write in [false, true] {
        assert!(matches!(
            Folder::open(&dir.0, &["junction".into()], write, write, || true),
            Err("unsafe_path")
        ));
    }
    assert!(
        Folder::open(
            &dir.0,
            &["junction".into(), "child".into()],
            true,
            true,
            || true
        )
        .is_err()
    );
    assert!(!outside.join("child").exists());
    fs::remove_dir(dir.file("junction")).unwrap();
    assert_eq!(fs::read(outside.join("sample")).unwrap(), b"unshared");
}

#[test]
fn creation_checks_lease_for_each_component_and_protects_the_original_on_rollback() {
    use std::cell::Cell;
    let dir = Sandbox::new();
    let root = dir.folder();
    let attempts = Cell::new(0);
    let remaining = || {
        let n = attempts.get();
        attempts.set(n + 1);
        n < 2
    };
    assert!(matches!(
        Folder::open(&dir.0, &["a".into(), "b".into()], true, true, remaining),
        Err("denied")
    ));
    assert!(dir.file("a").exists());
    assert!(!dir.file(r"a\b").exists());
    let path = dir.file("file");
    fs::write(&path, b"old").unwrap();
    let version = revision(&root.source("file").unwrap()).unwrap().1;
    let mut staged = Staging::new(root, "file", Some(version), || true).unwrap();
    staged.file.write_all(b"new").unwrap();
    attempts.set(0);
    assert_eq!(staged.commit(remaining), Err("denied"));
    assert_eq!(fs::read(path).unwrap(), b"old");
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 2);
}

#[test]
fn a_lost_receipt_is_bound_to_session_source_rights_and_digest() {
    use std::time::Duration;
    let dir = Sandbox::new();
    let mut session = Session::new(file_permissions(), dir.0.clone());
    let hash = digest(b"");
    let finish = json!({"op":"finish","transfer":ID,"digest":hash});
    let resume = json!({"op":"resume","transfer":ID,"source":"v1","offset":0,"digest":hash});
    assert!(request(&mut session, upload(0), &[])["ok"].is_object());
    let result = request(&mut session, finish.clone(), &[]);
    assert_eq!(result["ok"]["digest"], hash);
    fs::write(dir.file("file.bin"), b"later local edit").unwrap();
    session.suspended();
    assert_eq!(
        request(&mut session, resume.clone(), &[])["ok"]["offset"],
        0
    );
    assert_eq!(request(&mut session, finish.clone(), &[]), result);
    let mut wrong = resume;
    wrong["source"] = json!("v2");
    assert_eq!(request(&mut session, wrong, &[])["error"], "changed");
    let mut wrong = finish.clone();
    wrong["digest"] = json!(digest(b"different"));
    assert_eq!(request(&mut session, wrong, &[])["error"], "integrity");
    session.rights.write = false;
    assert_eq!(
        request(&mut session, finish.clone(), &[])["error"],
        "denied"
    );
    session.rights.write = true;
    session.receipt.as_mut().unwrap().at -= Duration::from_secs(91);
    assert_eq!(
        request(&mut session, finish, &[])["error"],
        "transfer_missing"
    );
    assert_eq!(fs::read(dir.file("file.bin")).unwrap(), b"later local edit");
}

#[test]
fn disk_full_mid_chunk_closes_staging_and_preserves_the_replacement_target() {
    let dir = Sandbox::new();
    let folder = dir.folder();
    fs::write(dir.file("file.bin"), b"original").unwrap();
    let version = folder.list(0, || true).unwrap().entries.remove(0).version;
    let mut rights = file_permissions();
    rights.replace = true;
    let mut session = Session::new(rights, dir.0.clone());
    let mut start = upload(CHUNK + 4);
    start["replace"] = json!(version);
    assert!(request(&mut session, start.clone(), &[])["ok"].is_object());
    let first = json!({"op":"write","transfer":ID,"offset":0});
    let last = json!({"op":"write","transfer":ID,"offset":CHUNK});
    assert_eq!(
        request(&mut session, first, &vec![42; CHUNK])["ok"]["offset"],
        CHUNK
    );
    session.active.as_mut().unwrap().disk_full_after = Some(2);
    assert_eq!(
        request(&mut session, last.clone(), b"last")["error"],
        "disk_full"
    );
    assert_eq!(
        request(&mut session, last, b"last")["error"],
        "transfer_missing"
    );
    assert_eq!(fs::read(dir.file("file.bin")).unwrap(), b"original");
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 1);
    // Neither the directory nor the target remains locked by the failed upload.
    assert!(request(&mut session, start, &[])["ok"].is_object());
    drop(session);
    fs::remove_file(dir.file("file.bin")).unwrap();
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
}

#[test]
fn quota_and_failed_chunks_leave_no_partial_publication() {
    let dir = Sandbox::new();
    let mut session = Session::new(file_permissions(), dir.0.clone());
    session.remaining = 3;
    assert_eq!(request(&mut session, upload(4), &[])["error"], "quota");
    assert!(request(&mut session, upload(3), &[])["ok"].is_object());
    let write = json!({"op":"write","transfer":ID,"offset":0});
    assert_eq!(
        request(&mut session, write.clone(), b"xx")["error"],
        "chunk_size"
    );
    assert_eq!(
        request(&mut session, write, b"xxx")["error"],
        "transfer_missing"
    );
    assert_eq!(fs::read_dir(dir.file("")).unwrap().count(), 0);
}
