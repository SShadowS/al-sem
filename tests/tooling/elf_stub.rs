//! ⟨TLS-308⟩ Stub binaries that are ELF files. cdo-speed keeps (and takes from its
//! cache) only regular, executable, non-empty ELF files, so a stub `alsem` written
//! as a shell script is refused like a crash's zero-filled file. A stub here is the
//! [`trampoline`] (a tiny C program, built once per test process with `cc`) with a
//! shell script appended after [`MARK`]: run, it reads its own file
//! (`/proc/self/exe`), finds the script after the LAST mark (the trampoline's own
//! text holds the mark once) and runs it with `/bin/sh -c <script> <argv0>
//! <args>...`, so `$0` and `"$@"` read as in a script. A copy keeps the script
//! (the bytes travel with the file), and two stubs differ exactly when their
//! scripts do.

use std::path::PathBuf;

/// The line between the trampoline's bytes and the stub's script.
pub const MARK: &str = "\n#TLS308-ELF-STUB#\n";

const SOURCE: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
static const char mark[] = "\n#TLS308-ELF-STUB#\n";
int main(int argc, char **argv) {
    FILE *f = fopen("/proc/self/exe", "rb");
    if (!f) return 126;
    static char buf[1 << 22];
    size_t n = fread(buf, 1, sizeof buf - 1, f);
    fclose(f);
    buf[n] = 0;
    size_t m = sizeof mark - 1;
    char *script = NULL;
    for (size_t i = 0; i + m <= n; i++)
        if (memcmp(buf + i, mark, m) == 0) script = buf + i + m;
    if (!script) return 126;
    char **a = calloc(argc + 4, sizeof *a);
    a[0] = "sh";
    a[1] = "-c";
    a[2] = script;
    for (int i = 0; i < argc; i++) a[3 + i] = argv[i];
    execv("/bin/sh", a);
    return 127;
}
"#;

/// The trampoline's path (built on first use, removed when this process exits with
/// clean_env's throwaway target, under which it lives).
pub fn trampoline() -> PathBuf {
    static PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let dir = crate::clean_env::throwaway_target().join(".elf-stub");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("trampoline.c");
        let exe = dir.join("trampoline");
        std::fs::write(&src, SOURCE).unwrap();
        let out = std::process::Command::new("cc")
            .args(["-O1", "-o"])
            .arg(&exe)
            .arg(&src)
            .output()
            .expect("run cc for the ELF stub trampoline");
        assert!(
            out.status.success(),
            "cc: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        exe
    })
    .clone()
}

/// The bytes of an ELF stub that runs `script` (a shell script).
pub fn stub(script: &str) -> Vec<u8> {
    let mut b = std::fs::read(trampoline()).unwrap();
    b.extend_from_slice(MARK.as_bytes());
    b.extend_from_slice(script.as_bytes());
    b
}

/// The shell lines that write an ELF stub of the script on stdin to `$1` (for a
/// stub cargo written in shell): `elf_stub_to "$f" <<'EOF' ... EOF`.
pub fn shell_fn() -> String {
    format!(
        "elf_stub_to() {{ cat '{}' > \"$1\" && printf '\\n#TLS308-ELF-STUB#\\n' >> \"$1\" && cat >> \"$1\" && chmod +x \"$1\"; }}\n",
        trampoline().display()
    )
}

#[test]
fn an_elf_stub_runs_its_script_with_its_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("tool");
    std::fs::write(&f, stub("echo \"$0|$1|$2\"\n")).unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bytes = std::fs::read(&f).unwrap();
    assert_eq!(&bytes[..4], b"\x7fELF");
    let out = crate::clean_env::command(&f)
        .args(["a b", "c"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{}|a b|c\n", f.display())
    );
}
