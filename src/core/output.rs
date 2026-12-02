//! Finding photos, deciding where results go, and writing them safely.

use super::config::{Conflict, FileOutput, FolderOutput, Settings};
use super::pipeline::{self, Edit, RenderOptions};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// A photo to process. `root` is the folder the user added, when the photo
/// was found by scanning a folder rather than picked on its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub path: PathBuf,
    pub root: Option<PathBuf>,
}

/// Expand files and folders into a de-duplicated, naturally sorted photo list.
pub fn collect(paths: &[PathBuf], settings: &Settings) -> Vec<Source> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if path.is_dir() {
            let mut found = Vec::new();
            scan(path, path, settings, &mut found);
            found.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
            for file in found {
                if seen.insert(file.clone()) {
                    out.push(Source { path: file, root: Some(path.clone()) });
                }
            }
        } else if pipeline::is_supported(path) && path.is_file() && seen.insert(path.clone()) {
            out.push(Source { path: path.clone(), root: None });
        }
    }
    out
}

fn scan(dir: &Path, root: &Path, settings: &Settings, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            // Never descend into our own output folder.
            let ours = dir == root
                && path
                    .file_name()
                    .map(|n| n.to_string_lossy().eq_ignore_ascii_case(&settings.subfolder_name))
                    .unwrap_or(false);
            if settings.include_subfolders && !ours {
                scan(&path, root, settings, out);
            }
        } else if kind.is_file() && pipeline::is_supported(&path) {
            out.push(path);
        }
    }
}

/// Compare so that "img2" sorts before "img10", ignoring case.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Strip characters Windows doesn't allow in file names.
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() { "photo".into() } else { cleaned }
}

pub fn apply_pattern(pattern: &str, stem: &str, w: u32, h: u32, preset: &str) -> String {
    let name = pattern
        .replace("{name}", stem)
        .replace("{w}", &w.to_string())
        .replace("{h}", &h.to_string())
        .replace("{preset}", preset);
    sanitize_name(&name)
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn stem_of(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "photo".into())
}

/// What the plan says about replacing files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub path: PathBuf,
    /// The destination replaces the source photo itself.
    pub overwrite: bool,
}

/// Where a photo is saved, before checking for existing files.
pub fn plan(source: &Source, settings: &Settings, w: u32, h: u32, preset: &str, ext: &str) -> Plan {
    let src = &source.path;
    let parent = src.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = stem_of(src);
    let patterned = || apply_pattern(&settings.name_pattern, &stem, w, h, preset);
    let in_folder_name = || if settings.rename_in_folders { patterned() } else { stem.clone() };
    let file = |name: String| format!("{name}.{ext}");
    let custom = settings.custom_folder.as_ref().filter(|p| !p.as_os_str().is_empty());

    match &source.root {
        None => {
            let mode = match settings.file_output {
                FileOutput::Custom if custom.is_none() => FileOutput::Suffix,
                other => other,
            };
            match mode {
                FileOutput::Suffix => Plan { path: parent.join(file(patterned())), overwrite: false },
                FileOutput::Subfolder => Plan {
                    path: parent.join(sanitize_name(&settings.subfolder_name)).join(file(in_folder_name())),
                    overwrite: false,
                },
                FileOutput::Custom => {
                    Plan { path: custom.unwrap().join(file(in_folder_name())), overwrite: false }
                }
                FileOutput::Overwrite => Plan { path: parent.join(file(stem)), overwrite: true },
            }
        }
        Some(root) => {
            let rel_dir = parent.strip_prefix(root).map(Path::to_path_buf).unwrap_or_default();
            let mode = match settings.folder_output {
                FolderOutput::Custom if custom.is_none() => FolderOutput::Sibling,
                other => other,
            };
            let base = match mode {
                FolderOutput::Sibling => {
                    let name = format!("{}{}", name_of(root), settings.folder_suffix);
                    match root.parent() {
                        Some(up) if !name_of(root).is_empty() => up.join(sanitize_name(&name)),
                        // A drive root has no sibling; fall back to a subfolder.
                        _ => root.join(sanitize_name(&settings.subfolder_name)),
                    }
                }
                FolderOutput::Subfolder => root.join(sanitize_name(&settings.subfolder_name)),
                FolderOutput::Custom => custom.unwrap().clone(),
                FolderOutput::Overwrite => {
                    return Plan { path: parent.join(file(stem)), overwrite: true };
                }
            };
            Plan { path: base.join(rel_dir).join(file(in_folder_name())), overwrite: false }
        }
    }
}

/// One-line description of where things will be saved, for the UI.
pub fn describe_destination(sources: &[Source], settings: &Settings) -> String {
    let any_files = sources.iter().any(|s| s.root.is_none());
    let any_folders = sources.iter().any(|s| s.root.is_some());
    let custom = settings
        .custom_folder
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| name_of(p));
    let one = sources.len() == 1;
    let files = match (settings.file_output, &custom) {
        (FileOutput::Custom, Some(folder)) => format!("in “{folder}”"),
        (FileOutput::Subfolder, _) => format!("in a “{}” folder", settings.subfolder_name),
        (FileOutput::Overwrite, _) if one => "over the original".into(),
        (FileOutput::Overwrite, _) => "over the originals".into(),
        _ if one => "next to the original".into(),
        _ => "next to the originals".into(),
    };
    let folders = match (settings.folder_output, &custom) {
        (FolderOutput::Custom, Some(folder)) => format!("in “{folder}”"),
        (FolderOutput::Subfolder, _) => format!("in a “{}” folder", settings.subfolder_name),
        (FolderOutput::Overwrite, _) => "over the originals".into(),
        _ => {
            let roots: std::collections::HashSet<_> = sources.iter().filter_map(|s| s.root.as_ref()).collect();
            match roots.iter().next() {
                Some(root) if roots.len() == 1 => {
                    format!("in “{}{}”", name_of(root), settings.folder_suffix)
                }
                _ => format!("in new “…{}” folders", settings.folder_suffix),
            }
        }
    };
    match (any_files, any_folders) {
        (true, true) if files != folders => format!("Saves photos {files}, folders {folders}"),
        (_, true) => format!("Saves {folders}"),
        _ => format!("Saves {files}"),
    }
}

/// Whether running now would replace any of the source photos.
pub fn replaces_originals(sources: &[Source], settings: &Settings) -> bool {
    sources.iter().any(|s| match s.root {
        None => settings.file_output == FileOutput::Overwrite,
        Some(_) => settings.folder_output == FolderOutput::Overwrite,
    })
}

fn numbered(path: &Path, n: u32) -> PathBuf {
    let stem = stem_of(path);
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{stem} ({n}).{ext}"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Reserve the final destination. Returns `None` when the photo should be
/// skipped. With `KeepBoth` an empty placeholder file is created atomically so
/// parallel workers (and parallel processes) never pick the same name.
fn reserve(plan: &Plan, source: &Path, conflict: Conflict) -> Result<Option<PathBuf>> {
    if let Some(dir) = plan.path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("Can't create {}", dir.display()))?;
    }
    if plan.overwrite {
        return Ok(Some(plan.path.clone()));
    }
    // Never clobber the source unless the user chose to overwrite.
    let hits_source = same_file(&plan.path, source);
    let conflict = if hits_source { Conflict::KeepBoth } else { conflict };
    match conflict {
        Conflict::Replace => Ok(Some(plan.path.clone())),
        Conflict::Skip => Ok((!plan.path.exists()).then(|| plan.path.clone())),
        Conflict::KeepBoth => {
            let mut candidate = plan.path.clone();
            for n in 2..10_000 {
                let taken = same_file(&candidate, source);
                if !taken {
                    match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
                        Ok(_) => return Ok(Some(candidate)),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => {
                            return Err(e).with_context(|| format!("Can't write {}", candidate.display()))
                        }
                    }
                }
                candidate = numbered(&plan.path, n);
            }
            bail!("Too many files named like {}", plan.path.display())
        }
    }
}

fn write_atomic(dst: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = dst.as_os_str().to_owned();
    tmp.push(".qprtmp");
    let tmp = PathBuf::from(tmp);
    let result = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, dst));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.with_context(|| format!("Can't write {}", dst.display()))
}

#[derive(Clone, Debug)]
pub struct Outcome {
    /// `None` when skipped because the destination already existed.
    pub path: Option<PathBuf>,
    #[allow(dead_code)]
    pub width: u32,
    #[allow(dead_code)]
    pub height: u32,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Render one photo and save it according to the settings.
pub fn process(
    source: &Source,
    edit: &Edit,
    opts: &RenderOptions,
    settings: &Settings,
    preset_name: &str,
) -> Result<Outcome> {
    let bytes_in = std::fs::metadata(&source.path).map(|m| m.len()).unwrap_or(0);
    let rendered = pipeline::render_file(&source.path, edit, opts)?;
    let plan = plan(
        source,
        settings,
        rendered.width,
        rendered.height,
        &sanitize_name(preset_name),
        rendered.format.extension(),
    );
    let Some(dst) = reserve(&plan, &source.path, settings.conflict)? else {
        return Ok(Outcome {
            path: None,
            width: rendered.width,
            height: rendered.height,
            bytes_in,
            bytes_out: 0,
        });
    };
    if let Err(e) = write_atomic(&dst, &rendered.bytes) {
        // Don't leave an empty placeholder behind.
        if std::fs::metadata(&dst).map(|m| m.len() == 0).unwrap_or(false) {
            let _ = std::fs::remove_file(&dst);
        }
        return Err(e);
    }
    // Overwriting with a different format leaves the old file behind; the
    // user asked for it to be replaced.
    if plan.overwrite && !same_file(&dst, &source.path) {
        let _ = std::fs::remove_file(&source.path);
    }
    Ok(Outcome {
        path: Some(dst),
        width: rendered.width,
        height: rendered.height,
        bytes_in,
        bytes_out: rendered.bytes.len() as u64,
    })
}

pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.0} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / KB / KB)
    } else {
        format!("{:.2} GB", b / KB / KB / KB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{FormatChoice, ResizeSpec};
    use image::{Rgb, RgbImage};

    fn photo(path: &Path, w: u32, h: u32) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 90])).save(path).unwrap();
    }

    fn file(path: &Path) -> Source {
        Source { path: path.to_path_buf(), root: None }
    }

    fn opts(settings: &Settings, spec: ResizeSpec) -> RenderOptions {
        RenderOptions::from_settings(settings, spec)
    }

    #[test]
    fn natural_order() {
        let mut names = vec!["img10.jpg", "IMG2.jpg", "img1.jpg", "a.jpg", "img02b.jpg"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["a.jpg", "img1.jpg", "IMG2.jpg", "img02b.jpg", "img10.jpg"]);
    }

    #[test]
    fn pattern_and_sanitizing() {
        assert_eq!(apply_pattern("{name}_{w}x{h}", "cat", 800, 600, ""), "cat_800x600");
        assert_eq!(apply_pattern("{name}-{preset}", "cat", 1, 1, "Full HD"), "cat-Full HD");
        assert_eq!(sanitize_name("a/b:c*?"), "a_b_c__");
        assert_eq!(sanitize_name("  "), "photo");
    }

    #[test]
    fn default_plan_for_single_photos_is_a_suffix_next_to_the_original() {
        let s = Settings::default();
        let p = plan(&file(Path::new("/pics/cat.jpeg")), &s, 800, 600, "Small", "jpg");
        assert_eq!(p, Plan { path: "/pics/cat_800x600.jpg".into(), overwrite: false });
    }

    #[test]
    fn default_plan_for_folders_is_a_sibling_folder_keeping_names_and_structure() {
        let s = Settings::default();
        let src = Source { path: "/pics/Trip/day1/cat.png".into(), root: Some("/pics/Trip".into()) };
        let p = plan(&src, &s, 800, 600, "Small", "png");
        assert_eq!(p.path, PathBuf::from("/pics/Trip_resized/day1/cat.png"));
        assert!(!p.overwrite);
    }

    #[test]
    fn other_output_modes() {
        let mut s = Settings::default();
        let src = file(Path::new("/pics/cat.png"));
        let dir = Source { path: "/pics/Trip/cat.png".into(), root: Some("/pics/Trip".into()) };

        s.file_output = FileOutput::Subfolder;
        s.folder_output = FolderOutput::Subfolder;
        assert_eq!(plan(&src, &s, 8, 6, "", "png").path, PathBuf::from("/pics/Resized/cat.png"));
        assert_eq!(plan(&dir, &s, 8, 6, "", "png").path, PathBuf::from("/pics/Trip/Resized/cat.png"));

        s.rename_in_folders = true;
        assert_eq!(plan(&src, &s, 8, 6, "", "png").path, PathBuf::from("/pics/Resized/cat_8x6.png"));
        s.rename_in_folders = false;

        s.file_output = FileOutput::Custom;
        s.folder_output = FolderOutput::Custom;
        // No folder chosen yet: fall back to the defaults.
        assert_eq!(plan(&src, &s, 8, 6, "", "png").path, PathBuf::from("/pics/cat_8x6.png"));
        assert_eq!(plan(&dir, &s, 8, 6, "", "png").path, PathBuf::from("/pics/Trip_resized/cat.png"));
        s.custom_folder = Some("/out".into());
        assert_eq!(plan(&src, &s, 8, 6, "", "png").path, PathBuf::from("/out/cat.png"));
        assert_eq!(plan(&dir, &s, 8, 6, "", "png").path, PathBuf::from("/out/cat.png"));

        s.file_output = FileOutput::Overwrite;
        s.folder_output = FolderOutput::Overwrite;
        assert_eq!(plan(&src, &s, 8, 6, "", "jpg"), Plan { path: "/pics/cat.jpg".into(), overwrite: true });
        assert_eq!(plan(&dir, &s, 8, 6, "", "png"), Plan { path: "/pics/Trip/cat.png".into(), overwrite: true });
    }

    #[test]
    fn collect_scans_folders_and_skips_our_output_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Trip");
        photo(&root.join("b10.jpg"), 8, 8);
        photo(&root.join("b2.jpg"), 8, 8);
        photo(&root.join("sub/c.png"), 8, 8);
        photo(&root.join("Resized/old.jpg"), 8, 8);
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let single = dir.path().join("solo.png");
        photo(&single, 8, 8);

        let mut s = Settings::default();
        let found = collect(&[root.clone(), single.clone(), single.clone()], &s);
        let names: Vec<_> = found.iter().map(|f| name_of(&f.path)).collect();
        assert_eq!(names, ["b2.jpg", "b10.jpg", "solo.png"]);
        assert_eq!(found[0].root.as_deref(), Some(root.as_path()));
        assert_eq!(found[2].root, None);

        s.include_subfolders = true;
        let found = collect(&[root.clone()], &s);
        let names: Vec<_> = found.iter().map(|f| name_of(&f.path)).collect();
        assert_eq!(names, ["b2.jpg", "b10.jpg", "c.png"]);
    }

    #[test]
    fn process_writes_next_to_original_and_keeps_both_on_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cat.jpg");
        photo(&src, 400, 300);
        let s = Settings::default();
        let o = opts(&s, ResizeSpec::fit(200, 200));

        let first = process(&file(&src), &Edit::default(), &o, &s, "Small").unwrap();
        assert_eq!(first.path.as_deref(), Some(dir.path().join("cat_200x150.jpg").as_path()));
        assert_eq!((first.width, first.height), (200, 150));
        assert!(first.bytes_out > 0 && first.bytes_in > 0);

        let second = process(&file(&src), &Edit::default(), &o, &s, "Small").unwrap();
        assert_eq!(second.path.as_deref(), Some(dir.path().join("cat_200x150 (2).jpg").as_path()));
        assert_eq!(image::image_dimensions(second.path.unwrap()).unwrap(), (200, 150));
        assert_eq!(image::image_dimensions(&src).unwrap(), (400, 300), "original untouched");
        // No temp files left behind.
        let leftovers = std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| name_of(&e.path()).ends_with(".qprtmp")).count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn replace_and_skip_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cat.png");
        photo(&src, 100, 100);
        let mut s = Settings::default();
        let o = opts(&s, ResizeSpec::percent(50.0));
        process(&file(&src), &Edit::default(), &o, &s, "").unwrap();

        s.conflict = Conflict::Skip;
        let skipped = process(&file(&src), &Edit::default(), &o, &s, "").unwrap();
        assert_eq!(skipped.path, None);

        s.conflict = Conflict::Replace;
        let replaced = process(&file(&src), &Edit::default(), &o, &s, "").unwrap();
        assert_eq!(replaced.path.as_deref(), Some(dir.path().join("cat_50x50.png").as_path()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_pattern_that_resolves_to_the_source_never_clobbers_it() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cat.png");
        photo(&src, 100, 100);
        let mut s = Settings::default();
        s.name_pattern = "{name}".into();
        s.conflict = Conflict::Replace;
        let o = opts(&s, ResizeSpec::percent(50.0));
        let out = process(&file(&src), &Edit::default(), &o, &s, "").unwrap();
        assert_eq!(out.path.as_deref(), Some(dir.path().join("cat (2).png").as_path()));
        assert_eq!(image::image_dimensions(&src).unwrap(), (100, 100));
    }

    #[test]
    fn overwrite_replaces_and_removes_the_old_format() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cat.png");
        photo(&src, 100, 80);
        let mut s = Settings::default();
        s.file_output = FileOutput::Overwrite;
        let o = opts(&s, ResizeSpec::percent(50.0));
        let out = process(&file(&src), &Edit::default(), &o, &s, "").unwrap();
        assert_eq!(out.path.as_deref(), Some(src.as_path()));
        assert_eq!(image::image_dimensions(&src).unwrap(), (50, 40));

        s.format = FormatChoice::Jpeg;
        let o = opts(&s, ResizeSpec::ORIGINAL);
        let out = process(&file(&src), &Edit::default(), &o, &s, "").unwrap();
        assert_eq!(out.path.as_deref(), Some(dir.path().join("cat.jpg").as_path()));
        assert!(!src.exists(), "old png removed");
    }

    #[test]
    fn folder_output_lands_in_sibling_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Trip");
        photo(&root.join("a.jpg"), 100, 100);
        photo(&root.join("sub/b.jpg"), 100, 100);
        let mut s = Settings::default();
        s.include_subfolders = true;
        let o = opts(&s, ResizeSpec::percent(50.0));
        for source in collect(&[root.clone()], &s) {
            process(&source, &Edit::default(), &o, &s, "").unwrap();
        }
        assert!(dir.path().join("Trip_resized/a.jpg").exists());
        assert!(dir.path().join("Trip_resized/sub/b.jpg").exists());
    }

    #[test]
    fn parallel_runs_never_collide() {
        use rayon::prelude::*;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cat.png");
        photo(&src, 60, 60);
        let s = Settings::default();
        let o = opts(&s, ResizeSpec::percent(50.0));
        let paths: Vec<_> = (0..12)
            .into_par_iter()
            .map(|_| process(&file(&src), &Edit::default(), &o, &s, "").unwrap().path.unwrap())
            .collect();
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), 12);
        for p in paths {
            assert_eq!(image::image_dimensions(p).unwrap(), (30, 30));
        }
    }

    #[test]
    fn destination_descriptions() {
        let s = Settings::default();
        let files = [file(Path::new("/p/a.jpg"))];
        assert_eq!(describe_destination(&files, &s), "Saves next to the original");
        let two = [file(Path::new("/p/a.jpg")), file(Path::new("/p/b.jpg"))];
        assert_eq!(describe_destination(&two, &s), "Saves next to the originals");
        assert!(!replaces_originals(&two, &s));
        let mut over = s.clone();
        over.file_output = FileOutput::Overwrite;
        assert!(replaces_originals(&two, &over));
        assert_eq!(describe_destination(&two, &over), "Saves over the originals");
        let folder = [Source { path: "/p/Trip/a.jpg".into(), root: Some("/p/Trip".into()) }];
        assert_eq!(describe_destination(&folder, &s), "Saves in “Trip_resized”");
    }

    #[test]
    fn sizes_read_nicely() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "2 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 300_000), "5.3 MB");
    }
}
