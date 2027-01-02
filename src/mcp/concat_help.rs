//! `motion_help`: Concat's API as its own source spells it
//! (`concat_api.txt`, made by tools/android/concat/reference.py).

use serde_json::{json, Value};

static REFERENCE: &str = include_str!("concat_api.txt");

fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    REFERENCE.split("@@ ").filter_map(|e| e.split_once('\n'))
}

const JJ: &str = r#"Making a JJ (jedag jedug), a beat-synced edit:
1. rustudio.files: find the song and the photos/videos the person imported. Ask if either is missing.
2. rustudio.beats {file: song}: beat times with strength 0..1.
3. project.create {name, video: 1080x1920 at 30}, then media.import and edit.apply addMedia/addClip. Read Command and catalogue.list first; never guess ids or field names.
4. Cut on beats: one clip per beat or per two beats, each ending exactly where the next starts. Put the song on its own audio track from 0.
5. On strong beats (strength > 0.6): a quick scale punch with setClipKey (bigger at the beat, back within 0.15 s), and flash or shake effects from the catalogue. Keep weak beats calm.
6. Check with rustudio.sheet {path, times: [just after several beats]}, fix what looks wrong, project.save.
7. export.run, export.status until done, rustudio.publish the file. Tell the person you checked still frames only, not the motion or the sound."#;

pub fn help(name: Option<&str>) -> Value {
    if name.is_some_and(|n| n.eq_ignore_ascii_case("jj")) {
        return json!({"name": "jj", "text": JJ});
    }
    if let Some(name) = name {
        if let Some((name, text)) = entries().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return json!({"name": name, "text": text});
        }
    }
    let index: Vec<String> = std::iter::once(("jj", "// How to make a beat-synced (jedag jedug) edit."))
        .chain(entries())
        .map(|(n, text)| {
            let first = text.lines().find_map(|l| l.strip_prefix("// ")).unwrap_or("");
            format!("{n}: {first}")
        })
        .collect();
    json!({"entries": index})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_answers_by_name_and_lists_itself() {
        assert!(help(Some("edit.apply"))["text"].as_str().is_some_and(|t| t.contains("command")));
        assert!(help(Some("command"))["text"].as_str().is_some_and(|t| t.contains("AddTextClip")));
        assert!(help(None)["entries"].as_array().is_some_and(|e| e.len() > 100));
        assert!(help(Some("no.such"))["entries"].is_array());
    }
}
