//! `motion_help`: Concat's API as its own source spells it
//! (`concat_api.txt`, made by tools/android/concat/reference.py).

use serde_json::{json, Value};

static REFERENCE: &str = include_str!("concat_api.txt");

fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    REFERENCE.split("@@ ").filter_map(|e| e.split_once('\n'))
}

const JJ: &str = r#"Making a JJ (jedag jedug), a beat-synced edit:
1. rustudio.files: find the song and the photos/videos the person imported. No song: {method: rustudio.songs, q: "phonk"} lists openly licensed ones, {method: rustudio.song_get, id} downloads one and gives its path and credit line; tell the person the credit. Commercial songs must come from the person. Ask if photos are missing.
2. rustudio.beats {file: song}: beat times with strength 0..1.
3. project.create {name, video: 1080x1920 at 30}, then media.import and edit.apply addMedia/addClip. Read Command and catalogue.list first; never guess ids or field names.
4. Cut on beats: one clip per beat or per two beats, each ending exactly where the next starts. Put the song on its own audio track from 0.
For keyframes read "ease" first; for a look the person asks for read "cinematic" or "brutal".
5. On strong beats (strength > 0.6): a quick scale punch with setClipKey (bigger at the beat, back within 0.15 s; at is a share of the clip, not seconds), and flash or shake effects from the catalogue. Keep weak beats calm.
6. Check with rustudio.sheet {path, times: [just after several beats]}, fix what looks wrong, project.save.
7. export.run, export.status until done, rustudio.publish the file. Tell the person you checked still frames only, not the motion or the sound."#;

const EASE: &str = r#"Smooth keys in Concat. setClipKey {clipId, property: scale|offsetX|offsetY|rotation|stretchX|stretchY|opacity, at, value, ease}.
- at is a share of the clip, 0..1, not seconds: at = seconds / clip duration.
- ease shapes the way INTO that key, as a CSS cubic bezier [x1,y1,x2,y2]. The default is linear, which looks stiff: always set it.
- offsetX/offsetY are shares of the frame (0.05 = 5%); scale 1 is the fitted size; rotation is degrees.
Curves: snap hit [0.16,1,0.3,1] | overshoot [0.34,1.56,0.64,1] | wind up [0.36,0,0.66,-0.56] | soft both ends [0.45,0,0.55,1] | slam into a cut [0.7,0,0.84,0] | cinematic drift [0.33,0,0.2,1].
In the Drawing workspace draw_anim the same ideas are ease names (smooth, strong_out, overshoot, anticipate...), set on the key the motion leaves."#;

const CINEMATIC: &str = r#"Cinematic style: slow, weighted, few effects. Read jj and ease first.
- Cuts every 2 or 4 beats, on the strong ones.
- Every clip drifts: scale 1.0 at 0 to 1.08 at 1 with [0.33,0,0.2,1]; alternate in and out between clips.
- Grade the same on all clips, in updateClip patch videoEffects: concat.teal-orange {amount 70}, concat.vignette {strength 40}, concat.film-grain {amount 8}, optionally concat.halation.
- Transitions (updateClip patch transitionIn {id, duration}): concat.fade-black 0.5 at section changes, concat.zoom-transition 0.4 at the drop. Most cuts stay hard.
- Titles short, fade in and out."#;

const BRUTAL: &str = r#"Brutal style: hard, fast, on the beat. Read jj and ease first.
- Cuts on every beat, every half beat in the drop; leave one quiet bar before the drop so it hits.
- On a strong beat: scale 1.35 at 0, back to 1.0 at (0.18 / duration) with [0.16,1,0.3,1]; add rotation 6 to 0 or -6 to 0, alternating.
- updateClip patch videoEffects, on strong beats only: concat.impact {amount 80, length 0.35}, or concat.flash {amount 90, length 0.25}, or concat.shake {amount 70, speed 70}; at the drop concat.glitch or concat.chromatic-aberration {shift 10}.
- Grade: concat.contrast-pop {contrast 1.4}, or concat.bleach-bypass.
- Transitions: concat.whip-pan 0.2, concat.zoom-blur-transition 0.2, concat.flash-transition 0.15, concat.glitch-transition 0.2.
- Do not put every effect on every cut: contrast between calm and hit is what makes it feel strong.
videoEffects replaces the whole list, so send every effect of the clip together. Check ids and knob ranges in catalogue.list."#;

const STYLES: &[(&str, &str, &str)] = &[
    ("jj", "How to make a beat-synced (jedag jedug) edit.", JJ),
    ("ease", "Keyframes and easing curves so motion is not stiff.", EASE),
    ("cinematic", "JJ style: slow, graded, filmic.", CINEMATIC),
    ("brutal", "JJ style: hard hits, shakes, flashes.", BRUTAL),
];

pub fn help(name: Option<&str>) -> Value {
    if let Some(name) = name {
        if let Some((name, _, text)) = STYLES.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name)) {
            return json!({"name": name, "text": text});
        }
        if let Some((name, text)) = entries().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return json!({"name": name, "text": text});
        }
    }
    let index: Vec<String> = STYLES
        .iter()
        .map(|(n, first, _)| format!("{n}: {first}"))
        .chain(entries().map(|(n, text)| {
            let first = text.lines().find_map(|l| l.strip_prefix("// ")).unwrap_or("");
            format!("{n}: {first}")
        }))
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
        for style in ["jj", "ease", "cinematic", "brutal"] {
            assert!(help(Some(style))["text"].is_string());
        }
        assert!(help(Some("no.such"))["entries"].is_array());
    }
}
