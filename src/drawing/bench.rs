//! Baseline timings for the raster engine. Run:
//! cargo test --release --lib drawing::bench -- --ignored --nocapture
use std::time::Instant;

use serde_json::{json, Value as J};

use super::{api, Studio};

fn run(st: &mut Studio, tool: &str, a: J) -> f64 {
    let t = Instant::now();
    api::call(st, tool, &a).unwrap_or_else(|e| panic!("{tool}: {e}"));
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore]
fn baseline() {
    for side in [1024usize, 2048] {
        let mut st = Studio::default();
        run(&mut st, "draw_canvas", json!({"action": "new", "width": side, "height": side}));
        for _ in 0..4 {
            run(&mut st, "draw_layer", json!({"action": "add"}));
        }
        let s = side as f64;
        let stroke = |y: f64| json!({"strokes": [{"points": [[10.0, y], [s / 2.0, y + 80.0], [s - 10.0, y]], "color": "#3060c0"}]});
        let strokes: f64 = (0..20).map(|i| run(&mut st, "draw_stroke", stroke(20.0 + i as f64 * 40.0))).sum();
        let view = run(&mut st, "draw_view", json!({"max_size": 768}));
        let blur = run(&mut st, "draw_filter", json!({"filter": "gaussian_blur", "radius": 8}));
        let fill = run(&mut st, "draw_fill", json!({"mode": "bucket", "x": 2, "y": 2, "color": "#ff8800"}));
        let save = std::env::temp_dir().join(format!("bench-{side}.rsd"));
        st.grants.push(std::env::temp_dir());
        let save = run(&mut st, "draw_canvas", json!({"action": "save", "path": save.to_str().unwrap()}));
        println!("{side}px: blur {blur:.0} ms, fill {fill:.0} ms, save {save:.0} ms");
        let undo = run(&mut st, "draw_edit", json!({"action": "undo"}));
        let layers: usize = st.doc.layers.iter().map(|l| l.px.len()).sum();
        println!("{side}px: stroke {:.1} ms, view {view:.1} ms, undo {undo:.1} ms, layers {} MB", strokes / 20.0, layers / 1_000_000);
    }
}
