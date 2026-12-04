//! Tries the browser's proxy and the computer's proxy setting (decision
//! 25) on their own, with no account, sign-in, or syncing:
//!
//! ```powershell
//! cargo run -p accordion-desktop --example try-browser -- https://ourhome.dedyn.io 60
//! ```
//!
//! A third and fourth argument add a second server after that many
//! seconds, as when an account is added while a browser is open.
//!
//! It serves the server's name for the given number of seconds, saying
//! each time it carries a browser connection, then removes the setting. On
//! macOS it asks for the Mac's password first, and the setting stays.

#[allow(dead_code)]
#[path = "../src/browser.rs"]
mod browser;

use std::time::Duration;

use accordion_sync::Client;
use accordion_sync::proxy::Proxy;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args
        .next()
        .expect("a server address, such as https://ourhome.dedyn.io");
    let seconds: u64 = args
        .next()
        .map_or(60, |s| s.parse().expect("a number of seconds"));
    let later = args.next().map(|origin| {
        let after: u64 = args
            .next()
            .map_or(10, |s| s.parse().expect("a number of seconds"));
        (origin, after)
    });
    let client = Client::new(&origin, None).expect("a server address");
    if let Err(err) = client.open_stream().await {
        println!("can't reach the server: {err}");
    }
    let proxy = Proxy::start().expect("the proxy starts");
    proxy.serve("try", client);
    match browser::setting::point_at(&proxy) {
        Ok(()) => println!("setting {}", proxy.script_url()),
        Err(browser::Problem::LeftAlone) => println!("left alone"),
        Err(browser::Problem::NotAllowed) => match browser::setting::allow(&proxy) {
            Ok(()) => println!("allowed, setting on port {}", proxy.port()),
            Err(err) => println!("{err}"),
        },
    }
    println!("ready");
    let mut carried = 0;
    for tick in 0..seconds * 4 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some((origin, after)) = &later
            && tick == after * 4
        {
            proxy.serve(
                "later",
                Client::new(origin, None).expect("a server address"),
            );
            let _ = browser::setting::point_at(&proxy);
            println!("added {origin}, setting {}", proxy.script_url());
        }
        if proxy.carried() != carried {
            carried = proxy.carried();
            println!("carried {carried}");
        }
    }
    browser::setting::remove();
    println!("removed");
}
