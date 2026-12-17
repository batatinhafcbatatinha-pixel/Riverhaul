use super::*;
use slint::platform::{
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    Platform, WindowAdapter,
};
struct TestPlatform(Rc<MinimalSoftwareWindow>);
impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn desktop_pages() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).unwrap();
    let ui = AppWindow::new().unwrap();
    ui.on_matches_settings(|q, s| s.to_lowercase().contains(&q.to_lowercase()));
    ui.set_settings(view::settings_from(&Default::default()));
    ui.set_add_video(ui.get_settings());
    ui.set_captchas(1);
    ui.set_web_login(true);
    ui.set_captcha_host("exemplo.org".into());
    ui.set_history_text("Hoje 28 MiB     •     Mês 102 MiB".into());
    ui.invoke_apply_theme(1);
    ui.show().unwrap();
    for (w, h) in [(900, 520), (1180, 720)] {
        window.set_size(slint::PhysicalSize::new(w, h));
        for page in 0..7 {
            ui.set_page(if page == 6 { 0 } else { page });
            ui.set_custom_video(page == 6);
            ui.set_show_add(page == 6);
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(w, h);
            ui.window().request_redraw();
            slint::platform::update_timers_and_animations();
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(pixels.make_mut_slice(), w as usize);
            }));
            assert!(pixels.as_slice().windows(2).any(|p| p[0] != p[1]));
            if let Some(dir) = std::env::var_os("VAZAO_TEST_RENDER") {
                let path = Path::new(&dir).join(format!("page-{page}-{w}.png"));
                let mut encoder = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
                encoder.set_color(png::ColorType::Rgb);
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(pixels.as_bytes())
                    .unwrap();
            }
        }
    }
    ui.hide().unwrap();
}
