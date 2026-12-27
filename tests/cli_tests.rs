use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use velvetpng::metadata::parse_and_validate_chunks;

const BIN: &str = env!("CARGO_BIN_EXE_velvetpng");
static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "velvetpng_cli_test_{prefix}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_test_png(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    let mut state: u32 = 0xDEAD_BEEF;
    for y in 0..height {
        for x in 0..width {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = ((state >> 24) as i32 % 5) - 2;
            pixels.push(((x * 255 / width.max(1)) as i32 + n).clamp(0, 255) as u8);
            pixels.push(((y * 255 / height.max(1)) as i32 - n).clamp(0, 255) as u8);
            pixels.push(128);
        }
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("Author".into(), "velvet-test".into())
            .expect("text chunk");
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&pixels).expect("data");
    }
    buf
}

fn make_hidden_alpha_png(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            if x < width / 2 {
                pixels.extend_from_slice(&[200, 100, 50, 0]);
            } else {
                pixels.extend_from_slice(&[(x * 16) as u8, (y * 16) as u8, 90, 255]);
            }
        }
    }
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&pixels).expect("data");
    }
    buf
}

fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("read_info");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("buf size")];
    let info = reader.next_frame(&mut buf).expect("next_frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn cli_single_file_to_output_and_verbose() {
    let dir = TempDir::new("single_out");
    let input_path = dir.path().join("in.png");
    let output_path = dir.path().join("out.png");
    let original = make_test_png(32, 32);
    fs::write(&input_path, &original).unwrap();

    let status = Command::new(BIN)
        .args([
            input_path.to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
            "--preset",
            "balanced",
            "-v",
        ])
        .output()
        .expect("run bin");

    assert_eq!(status.status.code(), Some(0));
    assert!(!status.stderr.is_empty());
    let out_bytes = fs::read(&output_path).expect("read out");
    let (w, h, _) = decode_png(&out_bytes);
    assert_eq!((w, h), (32, 32));
    // Original unchanged
    assert_eq!(fs::read(&input_path).unwrap(), original);
}

#[test]
fn cli_in_place_replaces_atomically_without_temp_leftovers() {
    let dir = TempDir::new("inplace");
    let input_path = dir.path().join("photo.png");
    fs::write(&input_path, make_test_png(24, 24)).unwrap();

    let out = Command::new(BIN)
        .args([input_path.to_str().unwrap(), "--force", "-l", "6"])
        .output()
        .expect("run bin");

    assert_eq!(out.status.code(), Some(0));
    let (w, h, _) = decode_png(&fs::read(&input_path).unwrap());
    assert_eq!((w, h), (24, 24));
    let entries: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1);
}

#[test]
fn cli_stdin_stdout_streaming() {
    let input = make_test_png(20, 20);
    let mut child = Command::new(BIN)
        .args(["-", "-o", "-", "--preset", "archival"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bin");

    child.stdin.take().unwrap().write_all(&input).unwrap();
    let out = child.wait_with_output().expect("wait");
    assert_eq!(out.status.code(), Some(0));
    let (w, h, _) = decode_png(&out.stdout);
    assert_eq!((w, h), (20, 20));
}

#[test]
fn cli_strip_and_keep_hidden_alpha() {
    let dir = TempDir::new("flags");
    let input_path = dir.path().join("alpha.png");
    let output_path = dir.path().join("alpha_out.png");
    fs::write(&input_path, make_hidden_alpha_png(16, 16)).unwrap();

    let out = Command::new(BIN)
        .args([
            input_path.to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
            "--preset",
            "lossless",
            "--strip",
            "--keep-hidden-alpha",
            "--force",
        ])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(0));
    let out_bytes = fs::read(&output_path).unwrap();
    let (_, _, decoded) = decode_png(&out_bytes);
    assert_eq!(&decoded[0..4], &[200, 100, 50, 0]);

    let txt_in = dir.path().join("txt.png");
    let txt_out = dir.path().join("txt_out.png");
    fs::write(&txt_in, make_test_png(16, 16)).unwrap();
    let out2 = Command::new(BIN)
        .args([
            txt_in.to_str().unwrap(),
            "-o",
            txt_out.to_str().unwrap(),
            "--preset",
            "lossless",
            "--strip",
            "--force",
        ])
        .output()
        .expect("run bin");
    assert_eq!(out2.status.code(), Some(0));
    let chunks = parse_and_validate_chunks(&fs::read(&txt_out).unwrap()).unwrap();
    assert!(!chunks.chunks.iter().any(|c| &c.chunk_type == b"tEXt"));
}

#[test]
fn cli_exit_codes_for_invalid_usage() {
    // --preset conflicts with --quality -> exit 2
    let out = Command::new(BIN)
        .args(["a.png", "--preset", "compact", "--quality", "40"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));

    // --quality > 100 -> exit 2
    let out = Command::new(BIN)
        .args(["a.png", "--quality", "101"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));

    // --output with multiple inputs -> exit 2
    let out = Command::new(BIN)
        .args(["a.png", "b.png", "-o", "out.png"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_batch_parallel_and_partial_failure_exit_codes() {
    let dir = TempDir::new("batch");
    let f1 = dir.path().join("one.png");
    let f2 = dir.path().join("two.png");
    let missing = dir.path().join("missing.png");
    fs::write(&f1, make_test_png(24, 24)).unwrap();
    fs::write(&f2, make_test_png(24, 24)).unwrap();

    // All succeed -> exit 0
    let ok = Command::new(BIN)
        .args([
            f1.to_str().unwrap(),
            f2.to_str().unwrap(),
            "-j",
            "2",
            "--force",
        ])
        .output()
        .expect("run bin");
    assert_eq!(ok.status.code(), Some(0));

    // One valid, one missing -> exit 4 (partial batch failure)
    let partial = Command::new(BIN)
        .args([
            f1.to_str().unwrap(),
            missing.to_str().unwrap(),
            "-j",
            "2",
            "--force",
        ])
        .output()
        .expect("run bin");
    assert_eq!(partial.status.code(), Some(4));

    // Single missing -> exit 1
    let fail = Command::new(BIN)
        .args([missing.to_str().unwrap()])
        .output()
        .expect("run bin");
    assert_eq!(fail.status.code(), Some(1));
}

#[test]
fn cli_rejects_jobs_zero_level_bounds_conflicting_flags_and_batch_stdin() {
    // --jobs 0 even on single input -> exit 2
    let out = Command::new(BIN)
        .args(["a.png", "--jobs", "0"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));

    // --level 0 and --level 10 -> exit 2
    for bad_level in ["0", "10"] {
        let out = Command::new(BIN)
            .args(["a.png", "--level", bad_level])
            .output()
            .expect("run bin");
        assert_eq!(out.status.code(), Some(2));
    }

    // --skip-if-larger conflicts with --force -> exit 2
    let out = Command::new(BIN)
        .args(["a.png", "--skip-if-larger", "--force"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));

    // stdin '-' in batch mode -> exit 2
    let out = Command::new(BIN)
        .args(["-", "b.png"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_relative_path_in_place_atomic_write() {
    let dir = TempDir::new("relpath");
    let fname = "photo.png";
    fs::write(dir.path().join(fname), make_test_png(32, 32)).unwrap();

    let out = Command::new(BIN)
        .current_dir(dir.path())
        .args([fname, "--preset", "balanced", "--force"])
        .output()
        .expect("run bin");
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    // Ensure no leftover .tmp files and output is valid PNG.
    let entries: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec![fname.to_string()]);
    let bytes = fs::read(dir.path().join(fname)).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn cli_quality_zero_and_hundred_and_presets() {
    let dir = TempDir::new("q_and_presets");
    let alpha_path = dir.path().join("alpha.png");
    let out_q0 = dir.path().join("out_q0.png");
    let alpha_bytes = make_hidden_alpha_png(16, 16);
    fs::write(&alpha_path, &alpha_bytes).unwrap();

    // --quality 0 preserves hidden RGB under alpha == 0 by default.
    let s0 = Command::new(BIN)
        .args([alpha_path.to_str().unwrap(), "-o", out_q0.to_str().unwrap(), "--quality", "0", "--force"])
        .status()
        .unwrap();
    assert_eq!(s0.code(), Some(0));
    let (_, _, orig_px) = decode_png(&alpha_bytes);
    let (_, _, q0_px) = decode_png(&fs::read(&out_q0).unwrap());
    assert_eq!(q0_px, orig_px);

    let in_path = dir.path().join("rgb.png");
    fs::write(&in_path, make_test_png(32, 32)).unwrap();
    for (flag, val) in [("--quality", "100"), ("--preset", "archival"), ("--preset", "compact")] {
        let out_p = dir.path().join(format!("out_{val}.png"));
        let st = Command::new(BIN)
            .args([in_path.to_str().unwrap(), "-o", out_p.to_str().unwrap(), flag, val, "--force"])
            .status()
            .unwrap();
        assert_eq!(st.code(), Some(0), "failed {flag} {val}");
        let (w, h, _) = decode_png(&fs::read(&out_p).unwrap());
        assert_eq!((w, h), (32, 32));
    }
}

#[test]
fn cli_strip_removes_metadata_even_when_skip_if_larger() {
    let dir = TempDir::new("strip_skip");
    let src_path = dir.path().join("secret.png");
    let out_path = dir.path().join("clean.png");

    let mut base = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut base, 1, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[42]).expect("data");
    }
    let secret = b"Prompt\0do-not-leak-this-secret";
    let mut with_secret = Vec::from(&base[..8]);
    let mut off = 8usize;
    while off < base.len() {
        let len = u32::from_be_bytes(base[off..off + 4].try_into().unwrap()) as usize;
        let ct = &base[off + 4..off + 8];
        let end = off + 12 + len;
        with_secret.extend_from_slice(&base[off..end]);
        if ct == b"IHDR" {
            with_secret.extend_from_slice(&(secret.len() as u32).to_be_bytes());
            with_secret.extend_from_slice(b"tEXt");
            with_secret.extend_from_slice(secret);
            let mut h = crc32fast::Hasher::new();
            h.update(b"tEXt");
            h.update(secret);
            with_secret.extend_from_slice(&h.finalize().to_be_bytes());
        }
        off = end;
    }

    // Separate output (-o) without --force must strip metadata.
    fs::write(&src_path, &with_secret).unwrap();
    let res_out = Command::new(BIN)
        .args([
            src_path.to_str().unwrap(),
            "-o",
            out_path.to_str().unwrap(),
            "--strip",
            "--level",
            "1",
            "--verbose",
        ])
        .output()
        .unwrap();
    assert_eq!(res_out.status.code(), Some(0));
    let clean_bytes = fs::read(&out_path).unwrap();
    assert!(!clean_bytes.windows(secret.len()).any(|w| w == secret));
    let stderr = String::from_utf8_lossy(&res_out.stderr);
    assert!(stderr.contains("stripped metadata"), "unexpected stderr: {stderr}");

    // In-place overwrite without --force must strip metadata too.
    let res_inplace = Command::new(BIN)
        .args([src_path.to_str().unwrap(), "--strip", "--level", "1"])
        .output()
        .unwrap();
    assert_eq!(res_inplace.status.code(), Some(0));
    let inplace_bytes = fs::read(&src_path).unwrap();
    assert!(!inplace_bytes.windows(secret.len()).any(|w| w == secret));
    assert_eq!(inplace_bytes, base);
}

#[cfg(unix)]
#[test]
fn cli_inplace_preserves_user_xattrs() {
    let dir = TempDir::new("xattr_preserve");
    let path = dir.path().join("tagged.png");
    fs::write(&path, make_test_png(64, 64)).unwrap();

    let tag_name = "user.xdg.tags";
    let tag_val = b"portrait,favorite";
    if let Err(err) = xattr::set(&path, tag_name, tag_val) {
        if matches!(
            err.kind(),
            std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
        ) {
            return;
        }
        panic!("unexpected xattr::set error: {err}");
    }

    let status = Command::new(BIN)
        .args([path.to_str().unwrap(), "--preset", "balanced", "--force"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    let got = xattr::get(&path, tag_name).expect("xattr::get");
    assert_eq!(got.as_deref(), Some(&tag_val[..]));

    // Also verify read-only (0444) files retain both `user.*` xattrs and exact 0444 mode.
    use std::os::unix::fs::PermissionsExt;
    let ro_path = dir.path().join("readonly_tagged.png");
    fs::write(&ro_path, make_test_png(64, 64)).unwrap();
    xattr::set(&ro_path, tag_name, tag_val).expect("xattr::set ro");
    fs::set_permissions(&ro_path, fs::Permissions::from_mode(0o444)).unwrap();

    let ro_status = Command::new(BIN)
        .args([ro_path.to_str().unwrap(), "--preset", "balanced", "--force"])
        .status()
        .unwrap();
    assert_eq!(ro_status.code(), Some(0));
    let ro_mode = fs::metadata(&ro_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(ro_mode, 0o444, "must restore exact 0444 mode");
    let ro_got = xattr::get(&ro_path, tag_name).expect("xattr::get ro");
    assert_eq!(
        ro_got.as_deref(),
        Some(&tag_val[..]),
        "user.* xattr must survive in-place overwrite of 0444 file"
    );

    // Also verify writable (0644) file retains `user.*` xattrs under restrictive `umask 0222`.
    let um_path = dir.path().join("umask_tagged.png");
    fs::write(&um_path, make_test_png(64, 64)).unwrap();
    fs::set_permissions(&um_path, fs::Permissions::from_mode(0o644)).unwrap();
    xattr::set(&um_path, tag_name, tag_val).expect("xattr::set um");
    let um_out = Command::new("sh")
        .args([
            "-c",
            "umask 0222 && exec \"$1\" \"$2\" --preset balanced --force",
            "sh",
            BIN,
            um_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        um_out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&um_out.stderr)
    );
    let um_mode = fs::metadata(&um_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(um_mode, 0o644, "must restore exact 0644 mode");
    let um_got = xattr::get(&um_path, tag_name).expect("xattr::get um");
    assert_eq!(
        um_got.as_deref(),
        Some(&tag_val[..]),
        "user.* xattr must survive under restrictive umask 0222"
    );

    // Refuse overwriting non-regular destinations (e.g. a directory or FIFO).
    let in_path = dir.path().join("src.png");
    fs::write(&in_path, make_test_png(16, 16)).unwrap();
    let dest_dir = dir.path().join("subdir");
    fs::create_dir(&dest_dir).unwrap();
    let dir_out = Command::new(BIN)
        .args([
            in_path.to_str().unwrap(),
            "-o",
            dest_dir.to_str().unwrap(),
            "--force",
        ])
        .output()
        .unwrap();
    assert_eq!(dir_out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&dir_out.stderr).contains("non-regular file"),
        "stderr: {}",
        String::from_utf8_lossy(&dir_out.stderr)
    );
}
