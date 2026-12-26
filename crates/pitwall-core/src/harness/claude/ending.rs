use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use super::TranscriptParse;
use crate::collector::Tail;
use crate::harness::{self, FileStamp, JsonlTail};

const WINDOWS: [u64; 5] = [256 << 10, 1 << 20, 4 << 20, 16 << 20, 64 << 20];
const HEAD_CAP: u64 = 1 << 20;

pub struct Ending {
    stamp: FileStamp,
    from_top: bool,
    head: TranscriptParse,
    tail: JsonlTail,
    parse: TranscriptParse,
}

impl Ending {
    fn certain(&self) -> bool {
        self.from_top || self.parse.settled
    }

    pub fn head(&self) -> &TranscriptParse {
        &self.head
    }

    pub fn state(&self) -> &TranscriptParse {
        &self.parse
    }

    pub fn tail(&self) -> Tail {
        if self.certain() {
            self.parse.tail()
        } else {
            Tail::Unknown
        }
    }

    pub fn refresh(slot: &mut Option<Self>, path: &Path, buf: &mut Vec<u8>) -> io::Result<bool> {
        let stamp = harness::stamp(path)?;
        if let Some(ending) = slot {
            if ending.stamp == stamp {
                return Ok(false);
            }
            if ending.stamp.inode == stamp.inode && stamp.len >= ending.stamp.len {
                ending.stamp = stamp;
                feed_to_end(&mut ending.tail, &mut ending.parse, buf)?;
                return Ok(true);
            }
        }
        *slot = Some(Self::read(path, stamp, buf)?);
        Ok(true)
    }

    fn read(path: &Path, stamp: FileStamp, buf: &mut Vec<u8>) -> io::Result<Self> {
        let mut ending = Self {
            stamp,
            from_top: false,
            head: read_head(path)?,
            tail: JsonlTail::new(path.to_path_buf()),
            parse: TranscriptParse::default(),
        };
        for window in WINDOWS {
            let start = stamp.len.saturating_sub(window);
            ending.from_top = start == 0;
            ending.tail = JsonlTail::resume_mid_line(path.to_path_buf(), start);
            ending.parse = TranscriptParse::default();
            feed_to_end(&mut ending.tail, &mut ending.parse, buf)?;
            if ending.certain() {
                break;
            }
        }
        Ok(ending)
    }
}

fn feed_to_end(
    tail: &mut JsonlTail,
    parse: &mut TranscriptParse,
    buf: &mut Vec<u8>,
) -> io::Result<()> {
    loop {
        tail.read_lines(buf, |line| parse.feed(line))?;
        if !tail.capped() {
            return Ok(());
        }
    }
}

fn read_head(path: &Path) -> io::Result<TranscriptParse> {
    let (file, _) = harness::open_regular(path)?;
    let mut parse = TranscriptParse::default();
    for line in BufReader::new(file.take(HEAD_CAP)).split(b'\n') {
        parse.feed(&String::from_utf8_lossy(&line?));
        if parse.cwd.is_some() && parse.first_record_at.is_some() {
            break;
        }
    }
    Ok(parse)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const SESSION: &str = include_str!("../../../tests/fixtures/harness-claude/session.jsonl");
    const TURNS: &str = r#"{"type":"user","message":{"content":"go"}}
{"type":"call-started","toolUseId":"t1"}
{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"text","text":"a"}]}}
{"type":"assistant","message":{"id":"m1","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Bash"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1"}]}}
{"type":"assistant","message":{"id":"m2","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t2","name":"Agent"}]}}
{"type":"assistant","isSidechain":true,"message":{"id":"s1","stop_reason":"end_turn","content":[]}}
{"type":"assistant","message":{"id":"m2","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t3","name":"Edit"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3"}]}}
{"type":"assistant","message":{"id":"m3","stop_reason":"end_turn","content":[]}}
{"type":"system","subtype":"turn_duration"}
{"type":"user","message":{"content":"<command-name>/model</command-name>"}}
"#;

    fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> TranscriptParse {
        let mut parse = TranscriptParse::default();
        lines.into_iter().for_each(|line| parse.feed(line));
        parse
    }

    #[test]
    fn a_settled_parse_of_any_suffix_agrees_with_the_whole_transcript() {
        for text in [TURNS, SESSION] {
            let lines: Vec<&str> = text.lines().collect();
            for end in 1..=lines.len() {
                let whole = parse(lines[..end].iter().copied()).tail();
                for start in 0..end {
                    let suffix = parse(lines[start..end].iter().copied());
                    if suffix.settled {
                        assert_eq!(suffix.tail(), whole, "lines {start}..{end}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_state_that_no_window_settles_is_unknown_rather_than_guessed() {
        let mut ending = Ending {
            stamp: harness::stamp(Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/Cargo.toml"
            )))
            .unwrap(),
            from_top: false,
            head: TranscriptParse::default(),
            tail: JsonlTail::new(PathBuf::new()),
            parse: parse(TURNS.lines().skip(4).take(1)),
        };
        assert_eq!(ending.tail(), Tail::Unknown);

        ending.from_top = true;
        assert_eq!(ending.tail(), Tail::InProgress);
    }
}
