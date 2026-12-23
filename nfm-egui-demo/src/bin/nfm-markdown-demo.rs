//! Shows a markdown file in a window, with its diagrams and pictures:
//! `nfm-markdown-demo FILE [--screenshot PNG]`.
use nfm_egui::{Appearance, Output, OutputConfig, OutputWriter, egui};
use std::path::PathBuf;

struct Demo {
    page: Output,
    appearance: Appearance,
    screenshot: Option<PathBuf>,
    frames: u32,
}
impl eframe::App for Demo {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let whole = ui.max_rect();
        ui.painter()
            .rect_filled(whole, 0.0, self.appearance.palette.background);
        let rect = whole.shrink(14.0);
        self.page.keys_in(&ctx, rect, &self.appearance);
        self.page.paint_in(ui, rect, &self.appearance, true, true);
        let Some(path) = &self.screenshot else { return };
        // Long enough for its figures to be drawn.
        self.frames += 1;
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
        if self.frames == 60 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(shot) = shot {
            let [width, height] = shot.size;
            let bytes: Vec<u8> = shot
                .pixels
                .iter()
                .flat_map(|pixel| pixel.to_array())
                .collect();
            image::save_buffer(
                path,
                &bytes,
                width as u32,
                height as u32,
                image::ColorType::Rgba8,
            )
            .expect("the screenshot is saved");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let file = PathBuf::from(
        args.next()
            .expect("nfm-markdown-demo FILE [--screenshot PNG]"),
    );
    let screenshot = args.next().and_then(|_| args.next()).map(PathBuf::from);
    let text = std::fs::read_to_string(&file).expect("the file is read");
    let folder = file.parent().map(PathBuf::from).unwrap_or_default();
    let mut document = nfm_markdown::DocumentWriter::default();
    document.markdown_with(&text, &nfm_markdown::Theme::default(), &|name| {
        std::fs::read(folder.join(name)).ok()
    });
    let writer = OutputWriter::new();
    writer.publish(document.finish());
    writer.finish();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 1100.0]),
        ..Default::default()
    };
    eframe::run_native(
        "nfm markdown",
        options,
        Box::new(move |_| {
            let config = OutputConfig {
                from_start: true,
                ..Default::default()
            };
            Ok(Box::new(Demo {
                page: Output::new("markdown", config, writer),
                appearance: Appearance::default(),
                screenshot,
                frames: 0,
            }))
        }),
    )
}
