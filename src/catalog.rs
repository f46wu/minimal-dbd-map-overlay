use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use strsim::levenshtein;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

const CREATOR: &str = "Hens333";

include!(concat!(env!("OUT_DIR"), "/bundled_maps.rs"));

enum MapImage {
    File(PathBuf),
    Bundled(&'static [u8]),
}

pub struct Map {
    pub name: String,
    pub label: String,
    image: MapImage,
    search: String,
    title: String,
    tab_title: String,
    has_suffix: bool,
}

pub fn fold(text: &str) -> String {
    let folded: String = text
        .nfd()
        .filter(|ch| !is_combining_mark(*ch) && !matches!(ch, '\'' | '’' | '‘'))
        .flat_map(char::to_lowercase)
        .collect();
    let mut parts = folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .peekable();
    if parts.peek() == Some(&"the") {
        parts.next();
    }
    parts.collect::<Vec<_>>().join(" ")
}

fn title(name: &str) -> &str {
    name.split(" (")
        .next()
        .unwrap_or(name)
        .trim_end_matches(" - Istari")
        .trim_end_matches(" EU")
        .trim_end_matches(" NA")
        .trim_end_matches(|ch: char| ch.is_ascii_digit())
        .trim_end()
}

impl Map {
    fn new(name: String, realm: &str, image: MapImage) -> Self {
        let label = format!("{name} ? {realm}");
        let map_title = title(&name);
        Self {
            title: fold(map_title),
            tab_title: fold(&format!("{realm} {map_title}")),
            has_suffix: map_title != name,
            search: fold(&label),
            label,
            name,
            image,
        }
    }

    pub fn decode(&self) -> image::ImageResult<image::DynamicImage> {
        match &self.image {
            MapImage::File(path) => image::ImageReader::open(path)?
                .with_guessed_format()?
                .decode(),
            MapImage::Bundled(bytes) => image::load_from_memory(bytes),
        }
    }

    pub fn matches(&self, folded_query: &str) -> bool {
        folded_query
            .split_whitespace()
            .all(|token| self.search.contains(token))
    }
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
}

fn images(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    entries(dir).filter_map(|entry| {
        let path = entry.path();
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        if !entry.file_type().ok()?.is_file()
            || !matches!(extension.as_str(), "gif" | "png" | "jpg" | "jpeg" | "webp")
        {
            return None;
        }
        Some((path.file_stem()?.to_str()?.to_owned(), path))
    })
}

pub fn load() -> Vec<Map> {
    let mut roots = Vec::new();
    if let Some(path) = env::var_os("DBD_MAPS_DIR") {
        roots.push(PathBuf::from(path));
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("maps"));
        if let Some(checkout) = dir.ancestors().find(|ancestor| {
            ancestor.join("Cargo.toml").is_file() && ancestor.join("maps").is_dir()
        }) {
            roots.push(checkout.join("maps"));
        }
    }
    roots.push(PathBuf::from("maps"));
    load_with_roots(roots)
}

fn load_with_roots(roots: Vec<PathBuf>) -> Vec<Map> {
    let mut maps = BTreeMap::new();
    for root in roots {
        let pack = if root
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(CREATOR))
        {
            root
        } else {
            root.join(CREATOR)
        };
        for realm in entries(&pack) {
            let realm_name = realm.file_name().to_string_lossy().into_owned();
            for (name, path) in images(&realm.path()) {
                let key = format!("{realm_name}/{name}").to_lowercase();
                maps.entry(key)
                    .or_insert_with(|| Map::new(name, &realm_name, MapImage::File(path)));
            }
        }
    }
    for &(realm, name, bytes) in BUNDLED_MAPS {
        let key = format!("{realm}/{name}").to_lowercase();
        maps.entry(key)
            .or_insert_with(|| Map::new(name.into(), realm, MapImage::Bundled(bytes)));
    }
    let mut maps: Vec<_> = maps.into_values().collect();
    maps.sort_by(|a, b| a.search.cmp(&b.search).then_with(|| a.label.cmp(&b.label)));
    maps
}

pub fn recognize(maps: &[Map], text: &str) -> Option<usize> {
    let lines: Vec<_> = text
        .lines()
        .map(fold)
        .filter(|line| line.chars().count() >= 4)
        .collect();
    let joined = lines.windows(2).map(|pair| pair.join(" "));
    let candidates: Vec<_> = lines.iter().cloned().chain(joined).collect();
    let mut best: Option<(usize, usize)> = None;
    let mut ambiguous = false;
    for (index, map) in maps.iter().enumerate() {
        if map.title.chars().count() < 4 {
            continue;
        }
        let tolerance = (map.title.chars().count() / 7).min(3);
        let Some(distance) = candidates
            .iter()
            .map(|line| levenshtein(line, &map.title).min(levenshtein(line, &map.tab_title)))
            .min()
            .filter(|distance| *distance <= tolerance)
        else {
            continue;
        };
        if let Some((best_distance, best_index)) = best {
            if distance > best_distance {
                continue;
            }
            if distance == best_distance {
                let previous = &maps[best_index];
                if map.title != previous.title {
                    ambiguous = true;
                    continue;
                }
                if map.has_suffix || !previous.has_suffix {
                    continue;
                }
            } else {
                ambiguous = false;
            }
        }
        best = Some((distance, index));
    }
    best.filter(|_| !ambiguous).map(|(_, index)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_only_hens333_maps() {
        let maps = load();
        assert!(!maps.is_empty());
        assert!(maps.iter().all(|map| {
            let MapImage::File(path) = &map.image else {
                return true;
            };
            path.parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .is_some_and(|name| name.eq_ignore_ascii_case(CREATOR))
        }));
    }

    #[test]
    fn loads_and_decodes_the_map_pack_without_external_folders() {
        let maps = load_with_roots(Vec::new());
        assert!(!maps.is_empty());
        assert_eq!(maps.len(), BUNDLED_MAPS.len());
        for map in maps {
            assert!(matches!(map.image, MapImage::Bundled(_)));
            assert!(map.decode().is_ok(), "could not decode {}", map.label);
        }
    }

    #[test]
    fn matches_a_wrapped_title_and_prefers_the_base_map() {
        let maps = [
            Map::new(
                "Raccoon City Police Station".into(),
                "Raccoon City",
                MapImage::Bundled(&[]),
            ),
            Map::new(
                "Raccoon City Police Station (1st Floor)".into(),
                "Raccoon City",
                MapImage::Bundled(&[]),
            ),
        ];
        assert_eq!(recognize(&maps, "RACCOON CITY\nPOLICE STATION"), Some(0));
        assert_eq!(recognize(&maps, "RACCOON CITY"), None);
        assert!(maps[1].matches(&fold("Police Floor")));
    }

    #[test]
    fn matches_a_tab_screen_title_with_its_realm() {
        let maps = [Map::new(
            "Hartshorne Mall".into(),
            "The Subdivisions",
            MapImage::Bundled(&[]),
        )];
        assert_eq!(
            recognize(&maps, "THE SUBDIVISIONS - HARTSHORNE MALL\nA"),
            Some(0)
        );
        assert_eq!(recognize(&maps, "THE SUBDIVISIONS"), None);
    }

    #[test]
    fn leaves_the_selected_map_in_place_on_ambiguous_ocr() {
        let maps = [
            Map::new("Blood Lodge".into(), "Autohaven", MapImage::Bundled(&[])),
            Map::new("Blood Ledge".into(), "Autohaven", MapImage::Bundled(&[])),
        ];
        assert_eq!(recognize(&maps, "BLOOD LIDGe"), None);
        assert_eq!(recognize(&maps, "BLOOD LODGE"), Some(0));
    }
}
