//! Cache Directory Tagging (<https://bford.info/cachedir/>): a directory holding a `CACHEDIR.TAG`
//! file whose first 43 bytes are the exact signature is a cache directory and is not indexed.

use std::io::Read;
use std::path::Path;

/// The exact 43-byte header that starts a valid `CACHEDIR.TAG`.
pub const CACHEDIR_SIGNATURE: &[u8; 43] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Cloud-only placeholder attributes (`OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS`):
/// opening such a file would make the provider download it just to check a name.
const CLOUD_ONLY: u32 = 0x1000 | 0x40000 | 0x400000;

/// Whether `tag` is a regular file starting with the exact Cache Directory Tagging signature.
/// Trailing text after the 43 bytes is allowed; a short, wrong or cloud-only tag is not valid.
pub fn is_cache_tag(tag: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    let Ok(md) = std::fs::symlink_metadata(tag) else {
        return false;
    };
    if !md.is_file() || md.file_attributes() & CLOUD_ONLY != 0 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(tag) else {
        return false;
    };
    let mut buf = [0u8; 43];
    f.read_exact(&mut buf).is_ok() && &buf == CACHEDIR_SIGNATURE
}

/// Whether `dir` holds a valid `CACHEDIR.TAG`.
pub fn is_cache_dir(dir: &Path) -> bool {
    is_cache_tag(&dir.join("CACHEDIR.TAG"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn only_the_exact_header_marks_a_cache_directory() {
        let t = TempDir::new("cachetag");
        assert!(!is_cache_dir(t.path()), "no tag file");
        std::fs::write(
            t.path().join("CACHEDIR.TAG"),
            b"Signature: 8a477f597d28d172789f06886806bc55",
        )
        .unwrap();
        assert!(is_cache_dir(t.path()), "exactly the 43-byte signature");
        std::fs::write(
            t.path().join("CACHEDIR.TAG"),
            b"Signature: 8a477f597d28d172789f06886806bc55\n# Cached data\n",
        )
        .unwrap();
        assert!(is_cache_dir(t.path()), "trailing text is allowed");
        std::fs::write(
            t.path().join("CACHEDIR.TAG"),
            b"Signature: 8a477f597d28d172789f06886806bc5",
        )
        .unwrap();
        assert!(!is_cache_dir(t.path()), "42 bytes is too short");
        std::fs::write(t.path().join("CACHEDIR.TAG"), b"not a cache tag").unwrap();
        assert!(!is_cache_dir(t.path()), "wrong text");
    }
}
