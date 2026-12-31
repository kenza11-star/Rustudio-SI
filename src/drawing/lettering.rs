//! Capital letters and digits as brush paths on a 4 x 6 grid, for headline
//! words painted with the brush engine. `|` separates strokes.

fn glyph(c: char) -> &'static str {
    match c.to_ascii_uppercase() {
        'A' => "06 20 46|13 33",
        'B' => "06 00 30 41 42 33 03|33 44 45 36 06",
        'C' => "41 30 10 01 05 16 36 45",
        'D' => "00 20 42 44 26 06 00",
        'E' => "40 00 06 46|03 33",
        'F' => "40 00 06|03 33",
        'G' => "41 30 10 01 05 16 36 45 43 23",
        'H' => "00 06|40 46|03 43",
        'I' => "10 30|20 26|16 36",
        'J' => "40 45 36 16 05",
        'K' => "00 06|40 04|13 46",
        'L' => "00 06 46",
        'M' => "06 00 23 40 46",
        'N' => "06 00 46 40",
        'O' => "10 30 41 45 36 16 05 01 10",
        'P' => "06 00 30 41 42 33 03",
        'Q' => "10 30 41 45 36 16 05 01 10|24 46",
        'R' => "06 00 30 41 42 33 03|23 46",
        'S' => "41 30 10 01 02 13 33 44 45 36 16 05",
        'T' => "00 40|20 26",
        'U' => "00 05 16 36 45 40",
        'V' => "00 26 40",
        'W' => "00 16 23 36 40",
        'X' => "00 46|40 06",
        'Y' => "00 23 40|23 26",
        'Z' => "00 40 06 46",
        '0' => "10 30 41 45 36 16 05 01 10|32 14",
        '1' => "11 20 26|16 36",
        '2' => "01 10 30 41 42 06 46",
        '3' => "00 40 22 43 45 36 16 05",
        '4' => "36 30 04 44",
        '5' => "40 00 02 32 43 45 36 06",
        '6' => "40 13 05 16 36 45 44 33 13",
        '7' => "00 40 16",
        '8' => "10 30 41 42 33 13 02 01 10|13 04 05 16 36 45 44 33",
        '9' => "33 13 02 01 10 30 41 43 16",
        '!' => "20 24|26 26",
        '?' => "01 10 30 41 23 24|26 26",
        '.' => "26 26",
        '-' => "13 33",
        _ => "",
    }
}

/// Brush paths for `text` with its top left at (x, y); letters are `size`
/// pixels tall. A newline starts a new line.
pub fn paths(text: &str, x: f32, y: f32, size: f32) -> Vec<Vec<(f32, f32)>> {
    let unit = size / 6.0;
    let (mut col, mut line) = (0.0f32, 0.0f32);
    let mut out = Vec::new();
    for c in text.chars() {
        if c == '\n' {
            (col, line) = (0.0, line + 1.0);
            continue;
        }
        for stroke in glyph(c).split('|').filter(|s| !s.is_empty()) {
            let points = stroke
                .split(' ')
                .filter_map(|p| {
                    let mut d = p.chars().filter_map(|d| d.to_digit(10));
                    Some((x + (col + d.next()? as f32) * unit, y + (line * 8.0 + d.next()? as f32) * unit))
                })
                .collect();
            out.push(points);
        }
        col += 5.5;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_and_digit_has_strokes_inside_its_cell() {
        for c in ('A'..='Z').chain('0'..='9') {
            let p = paths(&c.to_string(), 0.0, 0.0, 6.0);
            assert!(!p.is_empty(), "{c}");
            assert!(p.iter().flatten().all(|(x, y)| (0.0..=4.0).contains(x) && (0.0..=6.0).contains(y)), "{c}");
        }
        assert!(paths(" ", 0.0, 0.0, 6.0).is_empty());
    }
}
