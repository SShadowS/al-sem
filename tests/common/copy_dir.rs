//! ⟨TLS-238⟩ `copy_dir`, shared by the `cli` and `tooling` umbrellas.
#![allow(dead_code)]

/// Copy a directory tree (creating `dst`), for tests that edit a tempdir copy of a fixture.
pub fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).expect("mkdir");
    for entry in std::fs::read_dir(src).expect("read_dir") {
        let entry = entry.expect("dir entry");
        let to = dst.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).expect("copy");
        }
    }
}
