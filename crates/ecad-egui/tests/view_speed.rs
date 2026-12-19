//! Frame times of `DrawingView` on a large board. Ignored by default; run with
//! `python scripts/clean-build.py test --locked --release -p ecad-egui --test view_speed -- --ignored --nocapture`.

mod fixture;

use std::time::Instant;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::{DrawingView, Highlight};
use fixture::{Harness, arc};

fn time(label: &str, frames: u32, mut f: impl FnMut(u32)) {
    let t = Instant::now();
    for i in 0..frames {
        f(i);
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
    println!("{label}: {ms:.3} ms/frame");
}

#[test]
#[ignore = "timing"]
fn large_board_frame_times() {
    let d = board_drawing(&fixture::board(80, 50), &BoardOptions::default());
    let items: usize = d.layers.iter().map(|l| l.items.len()).sum();
    println!("items: {items}");
    let mut h = Harness::new();
    let mut view = DrawingView::new(arc(d));
    let none = Highlight::default();
    time("full frame with tessellation, idle", 20, |_| {
        h.frame(|ui| {
            view.show(ui, &none, &[]);
        });
    });
    for _ in 0..3 {
        h.frame_only(|ui| {
            view.show(ui, &none, &[]);
        });
    }
    time("idle, pointer outside", 50, |_| {
        h.frame_only(|ui| {
            view.show(ui, &none, &[]);
        });
    });
    h.hover(400.0, 300.0);
    time("idle, pointer resting on the board", 50, |_| {
        h.frame_only(|ui| {
            view.show(ui, &none, &[]);
        });
    });
    time("pointer moving", 50, |i| {
        h.hover(100.0 + i as f32 * 10.0, 300.0);
        h.frame_only(|ui| {
            view.show(ui, &none, &[]);
        });
    });
    let sel = Highlight {
        nets: std::collections::BTreeSet::from([3]),
        ..Highlight::default()
    };
    time("panning with a net highlighted", 30, |i| {
        view.camera.center[0] += 0.1 * (i as f32);
        h.frame_only(|ui| {
            view.show(ui, &sel, &[]);
        });
    });
    // Layers kept on the GPU: egui tessellates only text and feedback.
    let mut gpu = DrawingView::new(arc(board_drawing(
        &fixture::board(80, 50),
        &BoardOptions::default(),
    )));
    gpu.set_gpu(true);
    time("gpu layers: full frame with tessellation, first", 1, |_| {
        h.frame(|ui| {
            gpu.show(ui, &none, &[]);
        });
    });
    time("gpu layers: full frame with tessellation, idle", 20, |_| {
        h.frame(|ui| {
            gpu.show(ui, &none, &[]);
        });
    });
    time(
        "gpu layers: panning with a net highlighted, tessellated",
        30,
        |i| {
            gpu.camera.center[0] += 0.1 * (i as f32);
            h.frame(|ui| {
                gpu.show(ui, &sel, &[]);
            });
        },
    );
}
