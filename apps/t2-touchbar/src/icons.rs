// SPDX-License-Identifier: GPL-3.0-or-later

//! Icons for the tray row: freedesktop icon theme lookup by name, the raw
//! ARGB pixmaps tray items may send instead, and decoding both into a square
//! premultiplied pixmap of the size the row draws.

use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// Icon files larger than this are not decoded.
const MAX_ICON_BYTES: u64 = 1024 * 1024;
/// How far apart the color channels of a pixel may be for it to count as
/// grey.
const GREY_SPREAD: u8 = 24;

/// A decoded tray icon.
#[derive(Clone, Debug)]
pub struct TrayIcon {
    pub pixmap: Pixmap,
    /// Only grey pixels: drawn as a mask in the key color, like the built-in
    /// icons. Colour icons keep their colours.
    pub monochrome: bool,
}

impl TrayIcon {
    fn new(pixmap: Pixmap) -> Option<Self> {
        let mut visible = false;
        let mut monochrome = true;
        for pixel in pixmap.pixels() {
            if pixel.alpha() < 32 {
                continue;
            }
            visible = true;
            let color = pixel.demultiply();
            let (r, g, b) = (color.red(), color.green(), color.blue());
            if r.max(g).max(b) - r.min(g).min(b) > GREY_SPREAD {
                monochrome = false;
                break;
            }
        }
        visible.then_some(Self { pixmap, monochrome })
    }
}

/// One `IconPixmap` entry: width, height and ARGB32 in network byte order.
pub type RawPixmap = (i32, i32, Vec<u8>);

/// Picks the smallest raw pixmap at least `side` wide, else the largest, and
/// scales it to `side`.
pub fn from_raw(pixmaps: &[RawPixmap], side: u32) -> Option<TrayIcon> {
    let valid = pixmaps.iter().filter(|(w, h, data)| {
        *w > 0 && *h > 0 && data.len() == (*w as usize) * (*h as usize) * 4
    });
    let best = valid
        .clone()
        .filter(|(w, _, _)| *w as u32 >= side)
        .min_by_key(|(w, _, _)| *w)
        .or_else(|| valid.max_by_key(|(w, _, _)| *w))?;
    let (width, height, data) = best;
    let mut source = Pixmap::new(*width as u32, *height as u32)?;
    for (pixel, argb) in source.pixels_mut().iter_mut().zip(data.chunks_exact(4)) {
        *pixel = tiny_skia::ColorU8::from_rgba(argb[1], argb[2], argb[3], argb[0]).premultiply();
    }
    TrayIcon::new(fit(&source, side)?)
}

/// Draws `source` centered into a `side` square, keeping its aspect ratio.
fn fit(source: &Pixmap, side: u32) -> Option<Pixmap> {
    let mut target = Pixmap::new(side, side)?;
    let scale =
        (side as f32 / source.width() as f32).min(side as f32 / source.height() as f32);
    let x = (side as f32 - source.width() as f32 * scale) / 2.0;
    let y = (side as f32 - source.height() as f32 * scale) / 2.0;
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        ..PixmapPaint::default()
    };
    target.draw_pixmap(
        0,
        0,
        source.as_ref(),
        &paint,
        Transform::from_scale(scale, scale).post_translate(x, y),
        None,
    );
    Some(target)
}

/// Decodes an SVG or PNG file into a `side` square.
pub fn load_file(path: &Path, side: u32) -> Result<TrayIcon> {
    let metadata = fs::metadata(path).context("read icon metadata")?;
    if metadata.len() > MAX_ICON_BYTES {
        return Err(anyhow!("icon exceeds 1 MiB"));
    }
    let data = fs::read(path).context("read icon")?;
    let pixmap = match path.extension().and_then(|ext| ext.to_str()) {
        Some("svg") => {
            let options = resvg::usvg::Options::default();
            let tree = resvg::usvg::Tree::from_data(&data, &options).context("invalid SVG")?;
            let mut pixmap = Pixmap::new(side, side).ok_or_else(|| anyhow!("invalid size"))?;
            let size = tree.size();
            let scale = (side as f32 / size.width()).min(side as f32 / size.height());
            let x = (side as f32 - size.width() * scale) / 2.0;
            let y = (side as f32 - size.height() * scale) / 2.0;
            resvg::render(
                &tree,
                Transform::from_scale(scale, scale).post_translate(x, y),
                &mut pixmap.as_mut(),
            );
            pixmap
        }
        Some("png") => {
            let source = Pixmap::decode_png(&data).context("invalid PNG")?;
            fit(&source, side).ok_or_else(|| anyhow!("invalid size"))?
        }
        _ => return Err(anyhow!("unsupported icon format")),
    };
    TrayIcon::new(pixmap).ok_or_else(|| anyhow!("icon has no visible pixels"))
}

/// A directory of a theme with the nominal size of its icons.
struct ThemeDir {
    path: PathBuf,
    /// `None` for scalable directories.
    size: Option<u32>,
}

/// Finds icon files by name in the user's icon theme, the themes it
/// inherits, hicolor and the pixmaps directory. Theme indexes are read once.
pub struct Lookup {
    bases: Vec<PathBuf>,
    themes: Vec<String>,
    dirs: HashMap<String, Vec<ThemeDir>>,
    /// Resolved names, including misses, so a blinking icon reads no disk.
    cache: HashMap<(String, String), Option<PathBuf>>,
}

impl Lookup {
    pub fn new() -> Self {
        let mut bases = Vec::new();
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            let data_home = env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"));
            bases.push(data_home.join("icons"));
            bases.push(home.join(".icons"));
        }
        let data_dirs = env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
        bases.extend(
            data_dirs
                .split(':')
                .filter(|dir| !dir.is_empty())
                .map(|dir| Path::new(dir).join("icons")),
        );
        let mut lookup = Self {
            bases,
            themes: Vec::new(),
            dirs: HashMap::new(),
            cache: HashMap::new(),
        };
        let theme = current_theme().unwrap_or_else(|| "breeze".to_owned());
        lookup.add_theme(&theme);
        lookup.add_theme("hicolor");
        lookup
    }

    /// Adds `name` and, depth first, the themes it inherits.
    fn add_theme(&mut self, name: &str) {
        if self.themes.iter().any(|known| known == name) || self.themes.len() > 16 {
            return;
        }
        self.themes.push(name.to_owned());
        let mut dirs = Vec::new();
        let mut inherits = Vec::new();
        for base in &self.bases {
            let root = base.join(name);
            let Ok(index) = fs::read_to_string(root.join("index.theme")) else {
                continue;
            };
            let sections = parse_ini(&index);
            let Some(main) = sections.get("Icon Theme") else {
                continue;
            };
            if inherits.is_empty()
                && let Some(list) = main.get("Inherits")
            {
                inherits = split_list(list);
            }
            let mut listed = main.get("Directories").map_or_else(Vec::new, |d| split_list(d));
            listed.extend(main.get("ScaledDirectories").map_or_else(Vec::new, |d| split_list(d)));
            for dir in listed {
                let section = sections.get(dir.as_str());
                let scalable = section
                    .and_then(|s| s.get("Type"))
                    .is_some_and(|kind| kind == "Scalable");
                let size = section
                    .and_then(|s| s.get("Size"))
                    .and_then(|size| size.parse().ok());
                let scale: u32 = section
                    .and_then(|s| s.get("Scale"))
                    .and_then(|scale| scale.parse().ok())
                    .unwrap_or(1);
                dirs.push(ThemeDir {
                    path: root.join(&dir),
                    size: if scalable { None } else { size.map(|s: u32| s * scale) },
                });
            }
        }
        self.dirs.insert(name.to_owned(), dirs);
        for parent in inherits {
            self.add_theme(&parent);
        }
    }

    /// Resolves an icon name. `theme_path` is the item's own icon directory,
    /// searched first. Absolute paths are taken as they are.
    pub fn find(&mut self, name: &str, theme_path: &str, side: u32) -> Option<PathBuf> {
        if name.is_empty() {
            return None;
        }
        if name.starts_with('/') {
            return Path::new(name).is_file().then(|| PathBuf::from(name));
        }
        let key = (name.to_owned(), theme_path.to_owned());
        if let Some(found) = self.cache.get(&key) {
            return found.clone();
        }
        let found = self.find_uncached(name, theme_path, side);
        self.cache.insert(key, found.clone());
        found
    }

    fn find_uncached(&self, name: &str, theme_path: &str, side: u32) -> Option<PathBuf> {
        if !theme_path.is_empty()
            && let Some(path) = search_tree(Path::new(theme_path), name, 4)
        {
            return Some(path);
        }
        for theme in &self.themes {
            let Some(dirs) = self.dirs.get(theme) else {
                continue;
            };
            // Scalable first, then the closest raster size, larger before
            // smaller at the same distance.
            let mut best: Option<(u32, PathBuf)> = None;
            for dir in dirs {
                for ext in ["svg", "png"] {
                    let path = dir.path.join(format!("{name}.{ext}"));
                    if !path.is_file() {
                        continue;
                    }
                    let rank = match (ext, dir.size) {
                        ("svg", _) => 0,
                        (_, Some(size)) => 1 + 2 * size.abs_diff(side) + u32::from(size < side),
                        (_, None) => 1,
                    };
                    if best.as_ref().is_none_or(|(known, _)| rank < *known) {
                        best = Some((rank, path));
                    }
                }
            }
            if let Some((_, path)) = best {
                return Some(path);
            }
        }
        self.bases
            .iter()
            .filter_map(|base| base.parent())
            .map(|share| share.join("pixmaps"))
            .flat_map(|dir| ["svg", "png"].map(|ext| dir.join(format!("{name}.{ext}"))))
            .find(|path| path.is_file())
    }
}

/// Looks for `name.svg` or `name.png` below `root`, at most `depth` levels
/// down. Items ship their own icons either flat or as a small theme.
fn search_tree(root: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    for ext in ["svg", "png"] {
        let path = root.join(format!("{name}.{ext}"));
        if path.is_file() {
            return Some(path);
        }
    }
    if depth == 0 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = fs::read_dir(root)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    subdirs.sort();
    // Bigger raster sizes sort after smaller ones by name; scalable last.
    subdirs.reverse();
    subdirs
        .iter()
        .find_map(|dir| search_tree(dir, name, depth - 1))
}

/// The icon theme Plasma uses, from kdeglobals; GTK desktops fall back to
/// breeze through the caller.
fn current_theme() -> Option<String> {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    let body = fs::read_to_string(config.join("kdeglobals")).ok()?;
    parse_ini(&body)
        .get("Icons")?
        .get("Theme")
        .filter(|theme| !theme.is_empty())
        .cloned()
}

fn parse_ini(body: &str) -> HashMap<String, HashMap<String, String>> {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = name.to_owned();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(current.clone())
                .or_default()
                .insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    sections
}

fn split_list(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_pixmap_picks_the_smallest_large_enough_size() {
        let solid = |side: i32, argb: [u8; 4]| {
            (side, side, argb.repeat((side * side) as usize))
        };
        let icons = [
            solid(16, [255, 255, 0, 0]),
            solid(64, [255, 0, 0, 255]),
            solid(32, [255, 0, 255, 0]),
        ];
        let icon = from_raw(&icons, 24).unwrap();
        assert_eq!(icon.pixmap.width(), 24);
        let center = icon.pixmap.pixel(12, 12).unwrap().demultiply();
        assert_eq!((center.red(), center.green(), center.blue()), (0, 255, 0));
        assert!(!icon.monochrome);
    }

    #[test]
    fn grey_icons_are_monochrome_and_empty_ones_are_dropped() {
        let grey = (2, 2, [255, 0x23, 0x26, 0x29].repeat(4));
        assert!(from_raw(&[grey], 8).unwrap().monochrome);
        let clear = (2, 2, vec![0; 16]);
        assert!(from_raw(&[clear], 8).is_none());
        let broken = (4, 4, vec![255; 3]);
        assert!(from_raw(&[broken], 8).is_none());
    }

    #[test]
    fn theme_index_lists_directories_and_inheritance() {
        let sections = parse_ini(concat!(
            "[Icon Theme]\nName=Test\nInherits=breeze, hicolor\n",
            "Directories=22x22/apps,scalable/apps\n\n",
            "[22x22/apps]\nSize=22\n\n",
            "# comment\n[scalable/apps]\nType=Scalable\n",
        ));
        let main = &sections["Icon Theme"];
        assert_eq!(split_list(&main["Inherits"]), ["breeze", "hicolor"]);
        assert_eq!(sections["scalable/apps"]["Type"], "Scalable");
        assert_eq!(sections["22x22/apps"]["Size"], "22");
    }
}
