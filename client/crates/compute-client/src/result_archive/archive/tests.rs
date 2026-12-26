use super::*;
use std::os::unix::fs::symlink;

#[test]
fn resume_only_authenticated_prefix_and_never_duplicate_an_unconfirmed_member() -> Result<()> {
    let root = tempfile::tempdir()?;
    let key = crypto::generate_signing_key()?;
    let open = |limit| {
        Archive::open(
            root.path(),
            key.clone(),
            digest(b"account and job"),
            limit,
            b"{}",
        )
    };
    let mut a = open(4095)?;
    ensure!(open(4096).is_err());
    a.append(1, "task-00001.json", b"first")?;
    ensure!(a.append(2, "task-00002.json", b"second").is_err());
    // Interrupted write, not covered by the signed prefix.
    a.file.write_all(b"unfinished")?;
    drop(a);
    ensure!(Archive::open(root.path(), key.clone(), digest(b"other job"), 8192, b"{}").is_err());
    ensure!(
        Archive::open(
            root.path(),
            crypto::generate_signing_key()?,
            digest(b"account and job"),
            8192,
            b"{}"
        )
        .is_err()
    );
    let mut a = open(4096)?;
    assert_eq!(a.file.metadata()?.len(), 2048);
    assert_eq!(a.done(), 1);
    ensure!(a.append(1, "task-00001.json", b"altered").is_err());
    a.append(1, "task-00001.json", b"first")?;
    ensure!(a.append(3, "task-00003.json", b"third").is_err());
    a.append(2, "task-00002.json", b"second")?;
    let result = a.publish(2)?;
    let bytes = fs::read(root.path().join(OUTPUT))?;
    assert_eq!(result, (4096, digest(&bytes)));
    assert_eq!(open(8192)?.publish(2)?, result);
    assert_eq!(&bytes[1536..1541], b"first");
    assert_eq!(&bytes[2560..2566], b"second");
    assert_eq!(&bytes[3072..], &END);
    fs::write(root.path().join(OUTPUT), vec![0; 4096])?;
    ensure!(open(8192).is_err());
    Ok(())
}

#[test]
fn rejects_unsafe_files_and_never_overwrites_a_destination() -> Result<()> {
    for bad in [
        "",
        ".",
        "..",
        "../file",
        "file/child",
        "C:disk",
        "a\\b",
        "\n",
        "a\0",
    ] {
        ensure!(header(bad, 42).is_err());
    }
    ensure!(header("a", MAX_BLOB + 1).is_err());
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let key = crypto::generate_signing_key()?;
    let open = || Archive::open(root, key.clone(), digest(b"set"), 8192, b"[]");
    let mut a = open()?;
    a.append(1, "a", b"content")?;
    let stage = root.join(format!(".{}.part", a.state.nonce));
    let output = root.join(OUTPUT);
    net::private(&output, b"keep")?;
    ensure!(a.publish(1).is_err());
    assert_eq!(fs::read(&output)?, b"keep");
    ensure!(open().is_err());
    fs::remove_file(&output)?;
    let backup = root.join("backup");
    fs::rename(&stage, &backup)?;
    symlink(&backup, &stage)?;
    ensure!(open().is_err());
    fs::remove_file(&stage)?;
    fs::hard_link(&backup, &stage)?;
    ensure!(open().is_err());
    fs::remove_file(&backup)?;
    // Crash after no-clobber link but before the staging name was removed.
    fs::hard_link(&stage, &output)?;
    open()?.publish(1)?;
    ensure!(!stage.exists());
    let path = root.join(CHECKPOINT);
    let mut record: crypto::Envelope = net::load(&path)?;
    record.payload.push(' ');
    fs::write(&path, serde_json::to_vec(&record)?)?;
    ensure!(open().is_err());
    Ok(())
}

#[test]
#[ignore = "opt-in Linux disk test with python3"]
fn gigabyte_export() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = crypto::generate_signing_key()?;
    let open = || Archive::open(dir.path(), key.clone(), digest(b"large"), 2 << 30, b"[]");
    let mut a = open()?;
    for n in 1..=256 {
        if n == 129 {
            drop(a);
            a = open()?;
            assert_eq!(a.done(), 128);
        }
        a.append(
            n,
            &format!("task-{n:05}.bin"),
            &vec![(n % 256) as u8; 4 << 20],
        )?;
    }
    let (size, hash) = a.publish(256)?;
    let ok = std::process::Command::new("python3")
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import hashlib, sys, tarfile
with open(sys.argv[1],"rb") as f:
    assert hashlib.file_digest(f,"sha256").hexdigest()==sys.argv[2]
with tarfile.open(sys.argv[1],"r|") as tar:
    for n,entry in enumerate(tar):
        assert entry.isreg() and entry.mode==0o600
        assert entry.name==("index.json" if n==0 else f"task-{n:05}.bin")
        assert tar.extractfile(entry).read()==(b"[]" if n==0 else bytes([n%256])*(4<<20))
    assert n==256
"#,
        ])
        .arg(dir.path().join(OUTPUT))
        .arg(hash)
        .status()?;
    ensure!(ok.success());
    println!("verified 256 files, archive_bytes={size}, resumed_after=128");
    Ok(())
}
