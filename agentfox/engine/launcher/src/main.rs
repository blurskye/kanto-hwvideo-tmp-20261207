use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

const MAGIC: &[u8; 16] = b"AGENTFOX_ENGINE1";
const FOOTER_LEN: u64 = 56;

fn cache_root() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("XDG_CACHE_HOME") {
        return Ok(PathBuf::from(path).join("agentfox-engine"));
    }
    if let Some(home) = env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".cache/agentfox-engine"));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "HOME or XDG_CACHE_HOME is required",
    ))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(DIGITS[(byte >> 4) as usize] as char);
        output.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    output
}

fn unpack(
    executable: &Path,
    target: &Path,
    archive_offset: u64,
    archive_len: u64,
) -> io::Result<()> {
    let parent = target.parent().expect("cache target has parent");
    fs::create_dir_all(parent)?;
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;

    let temporary = parent.join(format!(".extract-{}", process::id()));
    let _ = fs::remove_dir_all(&temporary);
    fs::create_dir(&temporary)?;

    let result = (|| {
        let mut file = File::open(executable)?;
        file.seek(SeekFrom::Start(archive_offset))?;
        let compressed = file.take(archive_len);
        let decoder = zstd::stream::read::Decoder::new(compressed)?;
        let mut archive = tar::Archive::new(decoder);
        archive.unpack(&temporary)?;
        if !temporary.join("agentfox/agentfox").is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "embedded runtime does not contain agentfox/agentfox",
            ));
        }
        Ok(())
    })();

    if let Err(error) = result {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }

    match fs::rename(&temporary, target) {
        Ok(()) => Ok(()),
        Err(_) if target.join("agentfox/agentfox").is_file() => {
            fs::remove_dir_all(&temporary)?;
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&temporary);
            Err(error)
        }
    }
}

fn runtime() -> io::Result<PathBuf> {
    let executable = env::current_exe()?;
    let mut file = File::open(&executable)?;
    let file_len = file.metadata()?.len();
    if file_len < FOOTER_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing engine payload",
        ));
    }

    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    let mut digest = [0_u8; 32];
    let mut length = [0_u8; 8];
    let mut magic = [0_u8; 16];
    file.read_exact(&mut digest)?;
    file.read_exact(&mut length)?;
    file.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid engine payload",
        ));
    }

    let archive_len = u64::from_le_bytes(length);
    let archive_offset = file_len
        .checked_sub(FOOTER_LEN + archive_len)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid payload length"))?;
    let target = cache_root()?.join(hex(&digest));
    let engine = target.join("agentfox/agentfox");
    if !engine.is_file() {
        if target.exists() {
            fs::remove_dir_all(&target)?;
        }
        unpack(&executable, &target, archive_offset, archive_len)?;
    }
    Ok(engine)
}

fn main() {
    let engine = runtime().unwrap_or_else(|error| {
        eprintln!("agentfox-engine: {error}");
        process::exit(1);
    });
    let error = Command::new(engine).args(env::args_os().skip(1)).exec();
    eprintln!("agentfox-engine: {error}");
    process::exit(1);
}
