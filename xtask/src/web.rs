//! `native/lwv`: the page viewer (`lwv-page`, on Lightwebview) that ordinary links open in, built
//! with CMake, Ninja and zig from the sources `native/lwv/fetch.sh` fetches, and shipped beside the
//! app with the fonts pages use. Without those sources, or with RDTNATIVE_NO_WEB=1, the package has
//! neither and the app opens links in its text reader.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

const SRC: &str = "native/lwv";
const OUT: &str = "target/lwv-tv";

/// What the helper contains, and the notices that go with it.
const NOTICES: &[(&str, &str)] = &[
    ("Lightwebview", "lightwebview/LICENSE"),
    ("lexbor", "lightwebview/third_party/lexbor/LICENSE"),
    ("litehtml", "lightwebview/third_party/litehtml/LICENSE"),
    ("QuickJS-ng", "lightwebview/third_party/quickjs/LICENSE"),
    ("curl", "lightwebview/third_party/curl/COPYING"),
    ("nanosvg", "lightwebview/third_party/nanosvg/LICENSE.txt"),
    ("woff2", "lightwebview/third_party/woff2/LICENSE"),
    ("brotli", "lightwebview/third_party/brotli/LICENSE"),
    ("libwebp", "libwebp/COPYING"),
];

pub fn wanted() -> bool {
    if std::env::var("RDTNATIVE_NO_WEB").is_ok_and(|v| v == "1") {
        println!("web pages: left out (RDTNATIVE_NO_WEB)");
        return false;
    }
    let there = ["lightwebview", "libwebp"].iter().all(|d| Path::new(SRC).join("third_party").join(d).is_dir());
    if !there {
        println!("web pages: left out ({SRC}/third_party is missing; run {SRC}/fetch.sh to have them)");
    }
    there
}

pub fn helper() -> PathBuf {
    Path::new(OUT).join("ship/lwv-page")
}

/// cmake / ninja: on PATH, or where `pip install cmake ninja` put them.
fn tool(python: &str, name: &str) -> Result<PathBuf> {
    if Command::new(name).arg("--version").output().is_ok_and(|o| o.status.success()) {
        return Ok(name.into());
    }
    let code = "import sysconfig as s;print(s.get_path('scripts'));print(s.get_path('scripts','nt_user' if __import__('os').name=='nt' else 'posix_user'))";
    let out = Command::new(python).args(["-c", code]).output().context("running python")?;
    for dir in String::from_utf8_lossy(&out.stdout).lines() {
        for file in [format!("{name}.exe"), name.to_string()] {
            let p = Path::new(dir.trim()).join(file);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    bail!("{name} is needed for {SRC}: python -m pip install cmake ninja (or RDTNATIVE_NO_WEB=1 to go without web pages)")
}

pub fn build(python: &str) -> Result<()> {
    if !wanted() {
        return Ok(());
    }
    let ninja = tool(python, "ninja")?;
    if !Path::new(OUT).join("build.ninja").is_file() {
        let toolchain = std::env::current_dir()?.join(SRC).join("toolchain-tv.cmake");
        let zig = Command::new(python)
            .args(["-c", "import ziglang,os;d=os.path.dirname(ziglang.__file__);print(os.path.join(d,'zig.exe' if os.name=='nt' else 'zig').replace(os.sep,'/'))"])
            .output()
            .context("looking for zig")?;
        let zig = String::from_utf8_lossy(&zig.stdout).trim().to_string();
        if zig.is_empty() {
            bail!("zig is needed for {SRC}: python -m pip install ziglang==0.13.0");
        }
        let st = Command::new(tool(python, "cmake")?)
            .args(["-S", SRC, "-B", OUT, "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release"])
            .arg(format!("-DZIG={zig}"))
            .arg(format!("-DCMAKE_MAKE_PROGRAM={}", ninja.display()))
            .arg(format!("-DCMAKE_TOOLCHAIN_FILE={}", toolchain.display()))
            .status()
            .context("running cmake")?;
        if !st.success() {
            bail!("configuring {SRC} failed");
        }
    }
    let st = Command::new(&ninja).args(["-C", OUT, "lwv-page"]).status().context("running ninja")?;
    if !st.success() {
        bail!("building {SRC} failed");
    }
    std::fs::create_dir_all(helper().parent().unwrap())?;
    let st = Command::new(python)
        .args(["-m", "ziglang", "objcopy", "--strip-all"])
        .arg(Path::new(OUT).join("lwv-page"))
        .arg(helper())
        .status()
        .context("running zig objcopy")?;
    if !st.success() {
        bail!("stripping lwv-page failed");
    }
    println!("built {} ({} KiB)", helper().display(), std::fs::metadata(helper())?.len() / 1024);
    Ok(())
}

/// The cookie notices many sites share. Their scripts put them in, so the page's markup does not name them
/// and they are hidden on every page.
const CONSENT: &[&str] = &[
    "#onetrust-consent-sdk",
    "#didomi-host",
    "#CybotCookiebotDialog",
    "#CybotCookiebotDialogBodyUnderlay",
    "#usercentrics-root",
    "#usercentrics-cmp-ui",
    ".qc-cmp2-container",
    "#qc-cmp2-container",
    "div[id^=\"sp_message_container_\"]",
    "#cmpbox",
    "#cmpbox2",
    "#cmpwrapper",
    ".fc-consent-root",
    "#truste-consent-track",
    ".truste_overlay",
    ".truste_box_overlay",
    "#iubenda-cs-banner",
    "#cookiescript_injected",
    "#cookiescript_injected_wrapper",
    ".osano-cm-window",
    "#axeptio_overlay",
    "#tarteaucitronRoot",
    "#gdpr-consent-tool-wrapper",
    "#cookie-law-info-bar",
    ".cky-consent-container",
    ".cky-overlay",
    "#cmplz-cookiebanner-container",
    "#BorlabsCookieBox",
    "#cc-main",
    ".cc-window",
    "#cookie-notice",
    "#ketch-consent-banner",
    "#transcend-consent-manager",
    "#shopify-pc__banner",
];
/// Servers the lists let through whole, which a page read on a TV has no use for.
const MORE_FILTERS: &str = "||app-measurement.com^$third-party
||connect.facebook.net^$third-party
||doubleclick.net^$third-party
||googlesyndication.com^$third-party
||optimizely.com^$third-party
||tiqcdn.com^$third-party
";

/// What the package gets: (path in the app folder, contents, mode).
pub fn files() -> Result<Vec<(String, Vec<u8>, u32)>> {
    if !wanted() {
        return Ok(Vec::new());
    }
    let third = Path::new(SRC).join("third_party");
    let mut out = vec![("lwv-page".to_string(), std::fs::read(helper()).context("reading lwv-page")?, 0o755)];
    let fonts = third.join("lightwebview/third_party/liberation");
    for e in std::fs::read_dir(&fonts).with_context(|| format!("reading {}", fonts.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".ttf") || name.starts_with("LICENSE") {
            out.push((format!("web/{name}"), std::fs::read(e.path())?, 0o644));
        }
    }
    let lists = third.join("filters");
    let text = |name: &str| std::fs::read_to_string(lists.join(name)).with_context(|| format!("reading {name} (run {SRC}/fetch.sh)"));
    let (ads, trackers, cookies) = (text("easylist.txt")?, text("easyprivacy.txt")?, text("easylist-cookies.txt")?);
    let compiled = crate::blocklist::compile(&[&ads, &trackers, &cookies, MORE_FILTERS], CONSENT);
    println!("ad blocker: {} KiB", compiled.len() / 1024);
    out.push(("web/blocklist".into(), compiled, 0o644));
    let mut notices = Vec::new();
    for (name, file) in NOTICES {
        let text = std::fs::read(third.join(file)).with_context(|| format!("reading the licence of {name}"))?;
        notices.extend(format!("==== {name} ====\n\n").as_bytes());
        notices.extend(text);
        notices.extend(b"\n\n");
    }
    notices.extend(b"==== web/blocklist ====\n\nCompiled from EasyList, EasyPrivacy and the EasyList Cookie List by The EasyList authors (https://easylist.to/), used under the\nGNU General Public License, version 3 or later.\n\n");
    out.push(("web/LICENSES-lwv-page.txt".into(), notices, 0o644));
    Ok(out)
}
