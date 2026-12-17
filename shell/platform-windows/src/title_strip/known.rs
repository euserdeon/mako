//! The bars of apps as they were the last time, kept in a file of this user's: an app has its
//! marbles as soon as its window is there, also the first time since Mako started. One that is
//! slow to open may take seconds until its bar can be looked at.
//!
//! One line for each, with tabs in between. A line that is not understood is left out, and what is
//! wrong in one is set right by the first look at the window.

use std::path::PathBuf;

use shell_core::AppExe;

use super::read::{Reading, Room};

/// The first kind did not say of a bar that nothing was drawn in it.
const HEADER: &str = "mako-bars 2";
/// How many places of the bar the colour is kept of.
const COLOURS: usize = 64;

/// The bar of an app as it was the last time, for its next window to have the lights at once.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Known {
    pub app: AppExe,
    pub class: String,
    pub scale: f32,
    /// Which of minimizing and zooming it can.
    pub style: u32,
    pub reading: Reading,
    pub standard: bool,
    pub menu: bool,
    /// Behind other windows, and in front.
    pub looks: [Option<Reading>; 2],
}

impl Known {
    /// Whether it is of the same kind of window.
    pub fn is_of(&self, other: &Self) -> bool {
        (self.app, &self.class, self.style) == (other.app, &other.class, other.style)
    }

    /// Whether the file has to be written for this one, where it had `last`. Not for other colours
    /// alone, which change with what is behind the window.
    pub fn is_news(&self, last: Option<&Self>) -> bool {
        last.is_none_or(|last| {
            !self.reading.same_shape(&last.reading)
                || self.scale != last.scale
                || self.menu != last.menu
                || self.looks.each_ref().map(Option::is_some) != last.looks.each_ref().map(Option::is_some)
        })
    }

    fn line(&self) -> Option<String> {
        if self.class.contains(['\t', '\n', '\r']) {
            return None;
        }
        let r = &self.reading;
        let room = match r.room {
            Room::Free => -1,
            Room::Whole => -2,
            Room::Piece(cut) => cut,
        };
        let mut fields = vec![
            self.app.as_str().to_string(),
            self.class.clone(),
            self.scale.to_string(),
            self.style.to_string(),
            u8::from(self.standard).to_string(),
            u8::from(self.menu).to_string(),
            u8::from(r.tabs).to_string(),
            u8::from(r.is_blank()).to_string(),
        ];
        fields.extend([r.width, r.height, r.middle, r.buttons, room].map(|n| n.to_string()));
        fields.push(colours_of(r));
        fields.extend(self.looks.iter().map(|look| look.as_ref().map(colours_of).unwrap_or_default()));
        Some(fields.join("\t"))
    }

    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('\t').collect();
        let [app, class, scale, style, standard, menu, tabs, blank, w, h, middle, buttons, room, now, behind, front] =
            fields.try_into().ok()?;
        let (width, height): (i32, i32) = (w.parse().ok()?, h.parse().ok()?);
        let (middle, buttons): (i32, i32) = (middle.parse().ok()?, buttons.parse().ok()?);
        let room = match room.parse().ok()? {
            -1 => Room::Free,
            -2 => Room::Whole,
            cut if (0..=buttons).contains(&cut) => Room::Piece(cut),
            _ => return None,
        };
        let sound = (100..=20_000).contains(&width)
            && (10..=400).contains(&height)
            && (0..height).contains(&middle)
            && (1..width).contains(&buttons);
        if !sound {
            return None;
        }
        let colours = |text: &str| {
            let (left_ink, right_ink, tint) = parse_colours(text, width, height)?;
            Some(Reading::kept((width, height, middle, buttons), room, tabs == "1", blank == "1", left_ink, right_ink, tint))
        };
        let scale: f32 = scale.parse().ok()?;
        Some(Self {
            app: AppExe::new(app)?,
            class: class.to_string(),
            scale: (0.5..=8.0).contains(&scale).then_some(scale)?,
            style: style.parse().ok()?,
            reading: colours(now)?,
            standard: standard == "1",
            menu: menu == "1",
            looks: [colours(behind), colours(front)],
        })
    }
}

fn hex(colours: &[u32]) -> String {
    colours.iter().map(|ink| format!("{ink:08x}")).collect::<Vec<_>>().join(" ")
}

fn unhex(text: &str) -> Option<Vec<u32>> {
    text.split(' ').map(|ink| u32::from_str_radix(ink, 16).ok()).collect()
}

/// The colours of the left end and the right one from the top down, and some along the bar.
fn colours_of(reading: &Reading) -> String {
    let (len, rows) = (reading.tint.len(), reading.height.max(0) as usize);
    let few: Vec<u32> = (0..COLOURS.min(len))
        .map(|n| reading.tint[n * len / COLOURS.min(len)])
        .collect();
    let rows = |ink: &[u32]| hex(&ink[..rows.min(ink.len())]);
    [rows(&reading.left_ink), rows(&reading.right_ink), hex(&few)].join(",")
}

fn parse_colours(text: &str, width: i32, height: i32) -> Option<(Vec<u32>, Vec<u32>, Vec<u32>)> {
    let mut parts = text.split(',').map(unhex);
    let (left, right, few) = (parts.next()??, parts.next()??, parts.next()??);
    if left.len() != height as usize || right.len() != height as usize {
        return None;
    }
    let tint = (0..width as usize).map(|x| few[x * few.len() / width as usize]).collect();
    Some((left, right, tint))
}

fn file() -> Option<PathBuf> {
    // Those of the person who runs the tests are theirs: `title_strip_live` may be given others.
    if cfg!(test) {
        return std::env::var_os("MAKO_STRIP_BARS").map(PathBuf::from);
    }
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("MakoShell").join("bars.txt"))
}

pub(super) fn load(most: usize) -> Vec<Known> {
    let text = file().and_then(|file| std::fs::read_to_string(file).ok());
    text.map(|text| from_text(&text, most)).unwrap_or_default()
}

fn from_text(text: &str, most: usize) -> Vec<Known> {
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Vec::new();
    }
    lines.filter_map(Known::parse).take(most).collect()
}

fn to_text(known: &[Known]) -> String {
    let lines = known.iter().filter_map(Known::line);
    std::iter::once(HEADER.to_string())
        .chain(lines)
        .fold(String::new(), |text, line| text + &line + "\n")
}

/// Writes them beside the file first: one cut short would lose them all.
pub(super) fn save(known: &[Known]) {
    let Some(file) = file() else {
        return;
    };
    let text = to_text(known);
    let _ = std::thread::Builder::new()
        .name("mako-title-known".into())
        .spawn(move || {
            let fresh = file.with_extension("new");
            if std::fs::write(&fresh, text).is_ok() {
                let _ = std::fs::rename(&fresh, &file);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        let tint = (0..1920).map(|x| 0xFF00_0000 | (x * 64 / 1920)).collect();
        let reading = Reading::kept(
            (1920, 31, 16, 1778),
            Room::Piece(1030),
            false,
            false,
            vec![0xFF14_1414; 31],
            vec![0xFF15_1515; 31],
            tint,
        );
        Known {
            app: AppExe::new("studio.exe").unwrap(),
            class: "Studio Frame".into(),
            scale: 1.0,
            style: 0x30000,
            reading: reading.clone(),
            standard: false,
            menu: true,
            looks: [None, Some(reading)],
        }
    }

    #[test]
    fn what_is_kept_comes_back_as_it_was() {
        let all = [known()];
        assert_eq!(from_text(&to_text(&all), 9), all);
        assert!(from_text(&to_text(&all), 0).is_empty());
    }

    #[test]
    fn a_bar_with_nothing_in_it_is_still_one_when_it_comes_back() {
        let mut blank = known();
        let ink = vec![0xFF14_1414; 31];
        blank.reading =
            Reading::kept((1920, 31, 16, 1778), Room::Free, false, true, ink.clone(), ink.clone(), ink);
        let back = from_text(&to_text(&[blank, known()]), 9);
        assert_eq!(back.iter().map(|known| known.reading.is_blank()).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn a_line_that_is_wrong_is_left_out_and_the_others_stay() {
        let good = to_text(&[known()]);
        let line = good.lines().nth(1).unwrap();
        let text = format!(
            "{HEADER}\n\nnonsense\n{}\n{}\n{line}\n",
            line.replace("\t31\t16\t", "\t31\t900\t"),
            line.replacen("ff141414 ", "", 1),
        );
        assert_eq!(from_text(&text, 9), [known()]);
        assert!(from_text(&good.replace(HEADER, "mako-bars 1"), 9).is_empty());
    }

    #[test]
    fn the_file_is_not_written_for_other_colours() {
        let (old, mut new) = (known(), known());
        assert!(new.is_news(None));
        new.reading.left_ink[3] = 0xFF00_00FF;
        assert!(!new.is_news(Some(&old)));
        new.looks[0] = Some(new.reading.clone());
        assert!(new.is_news(Some(&old)), "how it looks behind others is known now");
        assert!(Known { menu: false, ..known() }.is_news(Some(&old)));
    }
}
