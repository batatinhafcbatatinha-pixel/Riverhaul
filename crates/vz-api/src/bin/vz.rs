use vz_engine::vz_core::{config::Config, data_dir};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = data_dir();
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let base = format!(
        "http://127.0.0.1:{}",
        Config::load(&dir.join("config.toml"))?.api_port
    );
    let req = match command.as_str() {
        "downloads" | "stats" | "plugins" => client.get(format!("{base}/{command}")),
        "search" => client
            .get(format!("{base}/search"))
            .query(&[("q", args.collect::<Vec<_>>().join(" "))]),
        "pause" | "start" | "now" | "top" | "up" | "down" | "bottom" => client.post(format!(
            "{base}/downloads/{}/{command}",
            args.next().ok_or("falta ID")?.parse::<i64>()?
        )),
        "limit" => {
            let id = args.next().ok_or("falta ID")?.parse::<i64>()?;
            // MB/s; 0 tira o limite.
            let mb = args
                .next()
                .ok_or("falta MB/s")?
                .replace(',', ".")
                .parse::<f64>()?;
            let bps = (mb > 0.0).then_some((mb * 1024.0 * 1024.0) as u64);
            client
                .patch(format!("{base}/downloads/{id}/limit"))
                .json(&bps)
        }
        "order" => client
            .patch(format!("{base}/queue/order"))
            .json(&args.next().ok_or("falta ordem")?),
        "add" => client
            .post(format!("{base}/links"))
            .json(&serde_json::json!({"urls":args.collect::<Vec<_>>()})),
        _ => {
            println!("vz downloads | stats | plugins | search TEXTO | pause ID | start ID | now ID | top ID | up ID | down ID | bottom ID | limit ID MB/s | order ORDEM | add URL...");
            return Ok(());
        }
    };
    let result = req
        .bearer_auth(std::fs::read_to_string(dir.join("api.token"))?)
        .send()
        .await?
        .error_for_status()?
        .json::<serde_json::Value>()
        .await?;
    println!("{result:#}");
    Ok(())
}
