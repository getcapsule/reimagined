use iced::advanced::{
    Renderer as _,
    graphics::Viewport,
    renderer::{Headless, Quad},
};
use iced::{Color, Rectangle, Shadow, Size, Vector};

#[test]
fn partial_redraws_preserve_unchanged_panel_pixels() -> anyhow::Result<()> {
    let renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(13.),
        Some("tiny-skia"),
    ));
    let Some(iced::Renderer::Secondary(mut renderer)) = renderer else {
        anyhow::bail!("software renderer unavailable");
    };
    for scale in [1., 1.5, 2.] {
        let size = Size::new((160. * scale) as u32, (120. * scale) as u32);
        let viewport = Viewport::with_physical_size(size, scale);
        let bounds = Rectangle::with_size(viewport.logical_size());
        renderer.reset(bounds);
        for panel in [
            Rectangle {
                x: 8.,
                y: 8.,
                width: 40.,
                height: 68.,
            },
            Rectangle {
                x: 8.,
                y: 86.,
                width: 144.,
                height: 26.,
            },
        ] {
            renderer.fill_quad(
                Quad {
                    bounds: panel,
                    shadow: Shadow {
                        color: Color::from_rgba(0., 0., 0., 0.38),
                        offset: Vector::new(0., 3.),
                        blur_radius: 10.,
                    },
                    ..Default::default()
                },
                Color::from_rgba(0.1, 0.1, 0.1, 0.5),
            );
        }
        let mut pixels = tiny_skia::Pixmap::new(size.width, size.height).expect("valid dimensions");
        let mut mask = tiny_skia::Mask::new(size.width, size.height).expect("valid dimensions");
        renderer.draw(
            &mut pixels.as_mut(),
            &mut mask,
            &viewport,
            &[bounds],
            Color::WHITE,
        );
        let original = pixels.data().to_vec();
        let halo = pixels
            .pixel((24. * scale) as u32, (78. * scale) as u32)
            .expect("shadow below panel");
        assert!(halo.red() < 255);
        for _ in 0..12 {
            for y in [16., 78., 92.] {
                let hover = Rectangle {
                    x: 16.,
                    y,
                    width: 14.,
                    height: 6.,
                };
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut mask,
                    &viewport,
                    &[hover],
                    Color::WHITE,
                );
            }
        }
        let changed = original
            .chunks_exact(4)
            .zip(pixels.data().chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 0, "unexpected change at scale {scale}");
    }
    Ok(())
}
