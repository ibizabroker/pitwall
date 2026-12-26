use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::encode::checksum;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

struct Stored {
    size: (u32, u32),
    content: u64,
}

struct OnScreen {
    source: [u32; 4],
    area: [u32; 4],
    z: i32,
    erased: BTreeSet<(u32, u32)>,
}

type Look = (u64, [u32; 4], [u32; 4], i32, BTreeSet<(u32, u32)>);

#[derive(Default)]
pub struct Model {
    pub size: (u32, u32),
    lost_images: bool,
    images: BTreeMap<u32, Stored>,
    placements: BTreeMap<(u32, u32), OnScreen>,
    cursor: (u32, u32),
    upload: Option<(BTreeMap<char, String>, Vec<u8>)>,
}

impl Model {
    pub fn new(columns: u16, rows: u16) -> Model {
        Model {
            size: (columns.into(), rows.into()),
            ..Model::default()
        }
    }

    pub fn looks(&self) -> BTreeSet<Look> {
        let look = |((id, _), p): (&(u32, u32), &OnScreen)| {
            (
                self.images[id].content,
                p.source,
                p.area,
                p.z,
                p.erased.clone(),
            )
        };
        self.placements.iter().map(look).collect()
    }

    pub fn depths(&self) -> Vec<i32> {
        self.placements.values().map(|p| p.z).collect()
    }

    pub fn covers(&self, column: u32, row: u32) -> bool {
        self.placements.values().any(|placed| {
            let [x, y, w, h] = placed.area;
            (x..x + w).contains(&column) && (y..y + h).contains(&row)
        })
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    pub fn highest_id(&self) -> u32 {
        self.images.keys().max().copied().unwrap_or(0)
    }

    pub fn lose_images(&mut self) {
        self.lost_images = true;
        self.images.clear();
        self.placements.clear();
    }

    pub fn write_text(&mut self, column: u32, row: u32) {
        for placed in self.placements.values_mut() {
            let [x, y, w, h] = placed.area;
            if (x..x + w).contains(&column) && (y..y + h).contains(&row) {
                placed.erased.insert((column, row));
            }
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut rest = std::str::from_utf8(bytes).unwrap();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("\x1b_G") {
                let (command, after) = after.split_once("\x1b\\").expect("unfinished command");
                self.command(command);
                rest = after;
            } else if let Some(after) = rest.strip_prefix("\x1b[") {
                let (to, after) = after.split_once('H').expect("only cursor moves");
                let (row, column) = to.split_once(';').unwrap();
                self.cursor = (
                    column.parse::<u32>().unwrap() - 1,
                    row.parse::<u32>().unwrap() - 1,
                );
                rest = after;
            } else {
                let saved = rest
                    .strip_prefix("\x1b7")
                    .or_else(|| rest.strip_prefix("\x1b8"));
                rest = saved.unwrap_or_else(|| panic!("stray bytes {:?}", rest.get(..20)));
            }
        }
        assert!(self.upload.is_none(), "an upload was left unfinished");
    }

    fn command(&mut self, command: &str) {
        let (keys, data) = command.split_once(';').unwrap_or((command, ""));
        let keys: BTreeMap<char, String> = keys
            .split(',')
            .map(|pair| pair.split_once('=').unwrap())
            .map(|(key, value)| (key.parse().unwrap(), value.to_owned()))
            .collect();
        assert_eq!(keys[&'q'], "2", "a reply would arrive as key presses");
        assert!(data.len() <= 4096);
        let number = |key| keys.get(&key).map(|v: &String| v.parse::<u32>().unwrap());
        match keys.get(&'a').map(String::as_str) {
            Some("t") | None => self.upload_part(keys, data),
            Some("p") => {
                let (id, placement) = (number('i').unwrap(), number('p').unwrap());
                let [x, y, w, h] = ['x', 'y', 'w', 'h'].map(|key| number(key).unwrap());
                let (width, height) = self.images.get(&id).expect("placed without an image").size;
                assert!(
                    w > 0 && h > 0 && x + w <= width && y + h <= height,
                    "outside the image"
                );
                let (columns, rows) = (number('c').unwrap(), number('r').unwrap());
                let (column, row) = self.cursor;
                assert!(columns > 0 && rows > 0);
                assert!(column + columns <= self.size.0 && row + rows <= self.size.1);
                assert_eq!(
                    keys[&'C'], "1",
                    "the cursor must stay, or the screen may scroll"
                );
                let on_screen = OnScreen {
                    source: [x, y, w, h],
                    area: [column, row, columns, rows],
                    z: keys[&'z'].parse().unwrap(),
                    erased: BTreeSet::new(),
                };
                self.placements.insert((id, placement), on_screen);
            }
            Some("d") => match keys[&'d'].as_str() {
                "A" => {
                    let (columns, rows) = self.size;
                    self.placements
                        .retain(|_, p| p.area[0] >= columns || p.area[1] >= rows);
                    let placed: BTreeSet<u32> = self.placements.keys().map(|(id, _)| *id).collect();
                    self.images.retain(|id, _| placed.contains(id));
                }
                "I" => {
                    let id = number('i').unwrap();
                    let known = self.images.remove(&id).is_some();
                    assert!(known || self.lost_images, "freed an unknown image");
                    self.placements.retain(|(image, _), _| *image != id);
                }
                "i" => {
                    let key = (number('i').unwrap(), number('p').unwrap());
                    assert!(self.placements.remove(&key).is_some(), "removed nothing");
                }
                other => panic!("delete {other} is not supported everywhere"),
            },
            Some(other) => panic!("action {other} is not supported everywhere"),
        }
    }

    fn upload_part(&mut self, keys: BTreeMap<char, String>, data: &str) {
        let more = keys[&'m'] == "1";
        let (first, mut encoded) = self.upload.take().unwrap_or((keys, Vec::new()));
        encoded.extend_from_slice(data.as_bytes());
        if more {
            assert_eq!(data.len() % 4, 0);
            self.upload = Some((first, encoded));
            return;
        }
        let [id, width, height] = ['i', 's', 'v'].map(|key| first[&key].parse::<u32>().unwrap());
        let packed = STANDARD.decode(encoded).unwrap();
        if first[&'f'] == "100" {
            decode_png(&packed, width, height);
        } else {
            assert_eq!((first[&'f'].as_str(), first[&'o'].as_str()), ("32", "z"));
            let pixels = miniz_oxide::inflate::decompress_to_vec_zlib(&packed).unwrap();
            assert_eq!(pixels.len() as u32, width * height * 4);
        }
        assert!(
            !self.images.contains_key(&id),
            "would take a picture off the screen"
        );
        let mut hasher = DefaultHasher::new();
        (width, height, packed).hash(&mut hasher);
        let content = hasher.finish();
        self.images.insert(
            id,
            Stored {
                size: (width, height),
                content,
            },
        );
    }
}

fn decode_png(file: &[u8], width: u32, height: u32) {
    let mut rest = file.strip_prefix(b"\x89PNG\r\n\x1a\n").unwrap();
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let (part, after) = rest[4..].split_at(4 + length);
        assert_eq!(after[..4], checksum(part).to_be_bytes());
        parts.push(part.split_at(4));
        rest = &after[4..];
    }
    let kinds: Vec<&[u8]> = parts.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(kinds, [b"IHDR", b"PLTE", b"tRNS", b"IDAT", b"IEND"]);
    let [header, colors, alphas, data, _] = [0, 1, 2, 3, 4].map(|at| parts[at].1);
    let sizes = [width.to_be_bytes(), height.to_be_bytes()].concat();
    assert_eq!(header, [&sizes[..], &[8, 3, 0, 0, 0]].concat());
    assert!(colors.len() == alphas.len() * 3 && alphas.len() <= 256);
    let rows = miniz_oxide::inflate::decompress_to_vec_zlib(data).unwrap();
    assert_eq!(rows.len() as u32, (width + 1) * height);
    for row in rows.chunks(width as usize + 1) {
        assert_eq!(row[0], 0, "only plain rows are written");
        assert!(
            row[1..]
                .iter()
                .all(|index| usize::from(*index) < alphas.len())
        );
    }
}
