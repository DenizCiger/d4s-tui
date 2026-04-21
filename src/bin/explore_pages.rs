/// Quick exploration binary: dumps thumbnail panel HTML and page label info
/// for two specific books to understand page labeling.
/// Run: cargo run --bin explore_pages
use chromiumoxide::browser::{Browser, BrowserConfig};
use d4s::models::SavedAccount;
use d4s::storage;
use futures::StreamExt;
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::sleep;

fn find_chrome() -> PathBuf {
    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return p;
        }
    }
    panic!("No Chrome/Edge found");
}

#[tokio::main]
async fn main() {
    let username = "deniz.ciger@gmx.at".to_owned();
    let saved = SavedAccount {
        username: username.clone(),
    };
    let password = storage::load_password(&saved)
        .expect("load_password failed")
        .expect("no password stored");

    let chrome = find_chrome();
    println!("Using browser: {}", chrome.display());

    let profile_dir = std::env::temp_dir().join("d4s-explore-profile");
    std::fs::create_dir_all(&profile_dir).unwrap();

    let (browser, mut handler) = Browser::launch(
        BrowserConfig::builder()
            .chrome_executable(&chrome)
            .with_head()
            .user_data_dir(&profile_dir)
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .launch_timeout(Duration::from_secs(30))
            .build()
            .unwrap(),
    )
    .await
    .expect("browser launch failed");

    let _handler_task = tokio::spawn(async move {
        while let Some(_) = handler.next().await {}
    });

    // Login
    println!("Logging in as {}...", username);
    let login_page = browser
        .new_page("https://digi4school.at/login")
        .await
        .unwrap();

    // Wait for ion-input fields
    println!("Waiting for login form...");
    for _ in 0..20 {
        sleep(Duration::from_secs(1)).await;
        let count: serde_json::Value = login_page
            .evaluate("document.querySelectorAll('ion-input').length")
            .await
            .unwrap()
            .into_value()
            .unwrap();
        if count.as_u64().unwrap_or(0) >= 2 {
            println!("Login form ready.");
            break;
        }
    }

    let inputs = login_page.find_elements("ion-input").await.unwrap();
    inputs[0]
        .click()
        .await
        .unwrap()
        .type_str(&username)
        .await
        .unwrap();
    sleep(Duration::from_millis(300)).await;
    inputs[1]
        .click()
        .await
        .unwrap()
        .type_str(&password)
        .await
        .unwrap();
    sleep(Duration::from_millis(300)).await;

    login_page
        .find_element("ion-button[color='primary']")
        .await
        .unwrap()
        .click()
        .await
        .unwrap();

    println!("Waiting for post-login redirect...");
    sleep(Duration::from_secs(6)).await;

    let _ = login_page.close().await;

    // Explore both books
    let books = [
        ("23s0726v6n6f", "Recht IV HAK"),
        ("25s5fk4qurek", "Betriebswirtschaft HTL"),
    ];

    for (code, name) in books {
        println!("\n{}", "=".repeat(60));
        println!("=== {} [{}] ===", name, code);
        let url = format!("https://digi4school.at/ebook/{}?page=1", code);
        let page = browser.new_page(&url).await.unwrap();
        println!("Navigating to {}...", url);

        // Poll until thumbnails appear (up to 30s)
        for i in 0..30 {
            sleep(Duration::from_secs(1)).await;
            let ready: serde_json::Value = page
                .evaluate(
                    r#"() => ({
                        thumbnail_count: document.querySelectorAll('#thumbnailPanel a.thumbnail').length,
                        pg1_data: document.querySelector('#pg1 > object')?.data ?? '',
                    })"#,
                )
                .await
                .unwrap()
                .into_value()
                .unwrap();
            println!("  [{}s] thumbnails={} pg1={}", i, ready["thumbnail_count"], ready["pg1_data"]);
            if ready["thumbnail_count"].as_u64().unwrap_or(0) > 0 {
                break;
            }
        }

        // Dump thumbnail attributes for first 15 pages
        let thumb_data: serde_json::Value = page
            .evaluate(
                r#"() => ({
                    thumbnail_data: Array.from(document.querySelectorAll('#thumbnailPanel a.thumbnail')).slice(0, 15).map((el, idx) => ({
                        index: idx,
                        href: el.href,
                        all_text: el.textContent.trim(),
                        all_attrs: Object.fromEntries(Array.from(el.attributes).map(a => [a.name, a.value])),
                        children: Array.from(el.children).map(c => ({
                            tag: c.tagName,
                            cls: c.className,
                            text: c.textContent.trim(),
                            attrs: Object.fromEntries(Array.from(c.attributes).map(a => [a.name, a.value])),
                            children: Array.from(c.children).map(gc => ({
                                tag: gc.tagName,
                                cls: gc.className,
                                text: gc.textContent.trim(),
                            })),
                        })),
                    })),
                    first_thumbnail_outer: document.querySelector('#thumbnailPanel a.thumbnail')?.outerHTML ?? 'NOT FOUND',
                    loadpage_html: document.querySelector('#loadPage')?.outerHTML?.slice(0, 800) ?? 'NOT FOUND',
                    pg1_object_outer: document.querySelector('#pg1 > object')?.outerHTML?.slice(0, 400) ?? 'NOT FOUND',
                })"#,
            )
            .await
            .unwrap()
            .into_value()
            .unwrap();

        println!("\n--- #pg1 object HTML ---");
        println!("{}", thumb_data["pg1_object_outer"]);
        println!("\n--- First thumbnail outer HTML ---");
        println!("{}", thumb_data["first_thumbnail_outer"]);
        println!("\n--- #loadPage HTML snippet ---");
        println!("{}", thumb_data["loadpage_html"]);
        println!("\n--- Thumbnail data (first 15) ---");
        println!(
            "{}",
            serde_json::to_string_pretty(&thumb_data["thumbnail_data"]).unwrap()
        );

        let _ = page.close().await;
    }

    println!("\nDone.");
}
