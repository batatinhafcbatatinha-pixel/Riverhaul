//! Notificações do sistema (toast do Windows, notificação no Linux/macOS).
//! Falhar em notificar nunca atrapalha o download: o erro é ignorado.

pub fn show(title: &str, body: &str) {
    use vz_engine::vz_core::lang::message;
    let (title, body) = (message(title), message(body));
    // Mostrar pode bloquear um pouco (COM/D-Bus): fica fora do runtime.
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("Riverhaul")
            .summary(&title)
            .body(&body)
            .show();
    });
}
