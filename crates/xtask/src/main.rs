//! Builds Crust and gathers everything it needs into one folder, or packages
//! a standalone Chrome-style Windows installer (`CrustSetup.exe`).
//!
//! usage:
//!   cargo xtask bundle [--release]
//!   cargo xtask installer [--release]

mod brand;
mod pak;

use editpe::constants::RT_GROUP_ICON;
use editpe::{Image, ResourceEntry, ResourceEntryName, VersionStringTable};
use flate2::Compression;
use flate2::write::GzEncoder;
use pak::Pak;
use std::env;
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const ICON: &[u8] = include_bytes!("../../../assets/crust.ico");
/// `crates/crust` and `crates/installer` ask Windows/Chromium for this icon by number.
const ICON_ID: u32 = 1;
const PACKAGE_MAGIC: &[u8; 8] = b"CRUSTPKG";
const IMAGES: [&str; 3] = [
    "chrome_100_percent.pak",
    "chrome_200_percent.pak",
    "resources.pak",
];

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["bundle"] => bundle(false).map(|f| f.join("crust.exe")),
        ["bundle", "--release"] => bundle(true).map(|f| f.join("crust.exe")),
        ["installer"] => build_installer(false),
        ["installer", "--release"] => build_installer(true),
        _ => Err("usage: cargo xtask <bundle|installer> [--release]".into()),
    };
    match result {
        Ok(out) => {
            println!("Crust is ready: {}", out.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn bundle(release: bool) -> Result<PathBuf> {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or("cargo".into()));
    cargo.args(["build", "--package", "crust", "--locked"]);
    if release {
        cargo.arg("--release");
    }
    if !cargo.status()?.success() {
        return Err("the build failed".into());
    }

    // This tool runs from <target>/debug, next to the build it packages.
    let tool = env::current_exe()?;
    let target = tool
        .ancestors()
        .nth(2)
        .ok_or("can't find the target folder")?;
    let built = target.join(if release { "release" } else { "debug" });
    let folder = target
        .join("bundle")
        .join(if release { "release" } else { "debug" });

    fs::create_dir_all(folder.join("locales"))?;
    copy(&built, &folder, &["dll", "dat", "bin"])?;
    for name in IMAGES {
        rewrite(&built.join(name), &folder.join(name), |pak| {
            brand::replace_logos(name, pak)?;
            if name == "resources.pak" {
                brand::remove_ai_settings(pak)?;
                brand::rename_webui_resources(pak)?;
            }
            Ok(())
        })?;
    }
    for entry in fs::read_dir(built.join("locales"))? {
        let entry = entry?;
        let text = folder.join("locales").join(entry.file_name());
        rewrite(&entry.path(), &text, |pak| {
            brand::rename(pak);
            Ok(())
        })?;
    }
    fs::copy(
        built.join("vk_swiftshader_icd.json"),
        folder.join("vk_swiftshader_icd.json"),
    )?;
    copy_license_notices(&folder)?;
    write_launcher(&built.join("bootstrap.exe"), &folder.join("crust.exe"))?;
    grant_appcontainer_read(&folder)?;
    Ok(folder)
}

/// Copies Chromium/CEF BSD-3-Clause notices (`LICENSE.txt`, `CREDITS.html`) and
/// Crust's `THIRD_PARTY_LICENSES.md` into the distributed bundle when present.
fn copy_license_notices(folder: &Path) -> Result<()> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo_root) = manifest_dir.ancestors().nth(2) {
        let notices = repo_root.join("THIRD_PARTY_LICENSES.md");
        if notices.is_file() {
            fs::copy(&notices, folder.join("THIRD_PARTY_LICENSES.md"))?;
        }
    }
    if let Some(cef_root) = env::var_os("CEF_PATH").map(PathBuf::from)
        && let Ok(versions) = fs::read_dir(&cef_root)
    {
        for ver in versions.flatten() {
            let plat = ver.path().join("cef_windows_x86_64");
            if plat.is_dir() {
                for name in ["LICENSE.txt", "CREDITS.html"] {
                    let src = plat.join(name);
                    if src.is_file() {
                        fs::copy(&src, folder.join(name))?;
                    }
                }
                break;
            }
        }
    }
    Ok(())
}

/// Builds the standalone Chrome-style `CrustSetup.exe` with the official toast icon
/// and a compressed `CRUSTPKG` overlay containing the entire browser bundle.
fn build_installer(release: bool) -> Result<PathBuf> {
    let bundle_dir = bundle(release)?;

    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or("cargo".into()));
    cargo.args(["build", "--package", "crust-installer", "--locked"]);
    if release {
        cargo.arg("--release");
    }
    if !cargo.status()?.success() {
        return Err("building crust-installer failed".into());
    }

    let tool = env::current_exe()?;
    let target = tool
        .ancestors()
        .nth(2)
        .ok_or("can't find the target folder")?;
    let profile = if release { "release" } else { "debug" };
    let stub = target.join(profile).join("crust-installer.exe");
    let out_dir = target.join("installer").join(profile);
    fs::create_dir_all(&out_dir)?;
    let setup_exe = out_dir.join("CrustSetup.exe");

    stamp_pe(
        &stub,
        &setup_exe,
        "Crust Installer",
        "crust-setup",
        "CrustSetup.exe",
    )?;
    append_bundle_payload(&bundle_dir, &setup_exe)?;
    Ok(setup_exe)
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

fn append_bundle_payload(bundle_dir: &Path, setup_exe: &Path) -> Result<()> {
    let mut files = Vec::new();
    collect_files(bundle_dir, bundle_dir, &mut files)?;

    let mut out = OpenOptions::new().read(true).write(true).open(setup_exe)?;
    let payload_offset = out.seek(SeekFrom::End(0))?;

    let mut total_uncompressed: u64 = 0;
    {
        let writer = BufWriter::with_capacity(256 * 1024, &mut out);
        let mut gz = GzEncoder::new(writer, Compression::fast());
        for (rel, path) in &files {
            let mut src = File::open(path)?;
            let len = src.metadata()?.len();
            gz.write_all(&(rel.len() as u32).to_le_bytes())?;
            gz.write_all(rel.as_bytes())?;
            gz.write_all(&len.to_le_bytes())?;
            io::copy(&mut src, &mut gz)?;
            total_uncompressed += len;
        }
        gz.write_all(&0u32.to_le_bytes())?;
        let mut writer = gz.finish()?;
        writer.flush()?;
    }

    let payload_end = out.seek(SeekFrom::End(0))?;
    let payload_len = payload_end - payload_offset;
    out.write_all(PACKAGE_MAGIC)?;
    out.write_all(&payload_offset.to_le_bytes())?;
    out.write_all(&payload_len.to_le_bytes())?;
    out.write_all(&total_uncompressed.to_le_bytes())?;
    out.flush()?;
    Ok(())
}

/// Writes a changed copy of one of Chromium's `.pak` files.
fn rewrite(
    from: &Path,
    to: &Path,
    change: impl FnOnce(&mut Pak) -> std::result::Result<(), String>,
) -> Result<()> {
    let mut pak = Pak::read(&fs::read(from)?)
        .ok_or_else(|| format!("{} is not a file this tool can read", from.display()))?;
    change(&mut pak)?;
    fs::write(to, pak.write().ok_or("too much to fit in the file")?)?;
    Ok(())
}

/// Copies files with these extensions, skipping ones that are already current.
fn copy(from: &Path, to: &Path, extensions: &[&str]) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let wanted = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extensions.contains(&extension));
        let Some(name) = path.file_name().filter(|_| wanted) else {
            continue;
        };
        let (source, copy) = (fs::metadata(&path)?, to.join(name));
        let current = fs::metadata(&copy).is_ok_and(|copy| {
            copy.len() == source.len() && copy.modified().ok() >= source.modified().ok()
        });
        if !current {
            fs::copy(&path, &copy)?;
        }
    }
    Ok(())
}

/// Turns CEF's launcher into `crust.exe` by giving it Crust's icon and name.
/// It loads `crust.dll` because the two share a name.
fn write_launcher(launcher: &Path, crust: &Path) -> Result<()> {
    stamp_pe(launcher, crust, "Crust", "crust", "crust.exe")
}

/// Stamps Crust's official toast icon (`MAINICON` + ID 1) and version metadata onto a PE binary.
fn stamp_pe(
    source: &Path,
    dest: &Path,
    description: &str,
    internal_name: &str,
    original_filename: &str,
) -> Result<()> {
    let mut image = Image::parse_file(source)?;
    let mut resources = image.resource_directory().cloned().unwrap_or_default();

    resources.set_main_icon(ICON.to_vec())?;
    let Some(ResourceEntry::Table(icons)) = resources
        .root_mut()
        .get_mut(ResourceEntryName::ID(RT_GROUP_ICON.into()))
    else {
        return Err("the binary has no icon table".into());
    };
    let main = icons
        .get(ResourceEntryName::from_string("MAINICON"))
        .cloned()
        .ok_or("the icon was not added")?;
    icons.insert(ResourceEntryName::ID(ICON_ID), main);

    let mut version = resources.get_version_info()?.unwrap_or_default();
    if version.strings.is_empty() {
        version.strings.push(VersionStringTable {
            key: "040904b0".into(),
            ..Default::default()
        });
    }
    for table in &mut version.strings {
        for (name, value) in [
            ("CompanyName", "Crust"),
            ("FileDescription", description),
            ("FileVersion", env!("CARGO_PKG_VERSION")),
            ("InternalName", internal_name),
            ("OriginalFilename", original_filename),
            ("ProductName", "Crust"),
            ("ProductVersion", env!("CARGO_PKG_VERSION")),
        ] {
            table.strings.insert(name.into(), value.into());
        }
    }
    resources.set_version_info(&version)?;

    image.set_resource_directory(resources)?;
    image.write_file(dest)?;
    Ok(())
}

/// Grants Windows AppContainer and LPAC utility processes read+execute access
/// to the bundle folder.
///
/// Chromium runs `MediaFoundationService` (used for hardware-secure PlayReady
/// SL3000 and protected Media Foundation playback) inside an AppContainer
/// sandbox. Installations under `C:\Program Files` inherit these rights from
/// Windows, whereas local bundle directories do not.
#[cfg(windows)]
fn system32_icacls() -> PathBuf {
    env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(r"System32\icacls.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\icacls.exe"))
}

#[cfg(windows)]
fn grant_appcontainer_read(folder: &Path) -> Result<()> {
    let output = Command::new(system32_icacls())
        .arg(folder)
        .args([
            "/grant",
            "*S-1-15-2-1:(OI)(CI)(RX)",
            "/grant",
            "*S-1-15-2-2:(OI)(CI)(RX)",
            "/T",
            "/Q",
        ])
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "icacls failed to grant AppContainer read access on {}: {}",
            folder.display(),
            stderr.trim()
        )
        .into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn grant_appcontainer_read(_folder: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn grant_appcontainer_read_applies_rx_aces() {
        let pid = std::process::id();
        let dir = env::temp_dir().join(format!("crust-xtask-acl-test-{pid}"));
        let sddl_file = env::temp_dir().join(format!("crust-xtask-acl-test-{pid}.sddl"));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_file(&sddl_file);
        fs::create_dir_all(&dir).expect("create temp test dir");
        fs::write(dir.join("probe.txt"), b"ok").expect("write probe file");

        grant_appcontainer_read(&dir).expect("grant_appcontainer_read should succeed");

        let out = Command::new("icacls")
            .arg(&dir)
            .arg("/save")
            .arg(&sddl_file)
            .arg("/Q")
            .output()
            .expect("export ACLs with icacls /save");
        assert!(out.status.success());

        // `icacls /save` writes locale-independent UTF-16LE SDDL strings where
        // `AC` is S-1-15-2-1 (All Application Packages) and `S-1-15-2-2` is
        // All Restricted Application Packages.
        let raw = fs::read(&sddl_file).expect("read exported SDDL");
        let utf16: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let sddl = String::from_utf16_lossy(&utf16);
        assert!(
            sddl.contains(";;;AC)") && sddl.contains(";;;S-1-15-2-2)"),
            "expected AppContainer (AC) and Restricted AppContainer (S-1-15-2-2) ACEs, got:\n{sddl}"
        );

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_file(&sddl_file);
    }
}
