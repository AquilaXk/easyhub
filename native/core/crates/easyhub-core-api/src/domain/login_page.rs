//! The browser pages of every loopback sign-in callback (success / failure), provider and MCP
//! alike (`providers/lib/oauth-page.mjs`). The callback server does not know the app language, so
//! the page is bilingual (Korean first).

const LOGO_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="10 14.8 76 66.4" aria-hidden="true">
  <path fill="currentColor" d="M32.37 81.2C36.16 81.2 39.59 80.46 42.58 79.11V80.15H55.52V54.4C55.52 47.21 59.25 44.01 64.6 44.01C69.99 44.01 73.11 47.3 73.11 53.53V80.15H86V51.16C86 39.45 79.64 32.87 69.77 32.87C63.24 32.87 58.63 35.72 55.52 40.81V14.8H42.58V34.86C39.68 33.52 36.38 32.78 32.8 32.78C19.17 32.78 10 42.65 10 56.77V60.24H42.58V63.16C41.46 68.31 37.74 71.51 31.97 71.51C26.93 71.51 23.46 69.18 22.28 65.59H10.48C12.19 74.8 21.14 81.2 32.37 81.2ZM42.58 51.99H22.19C22.85 46.2 26.71 42.61 32.54 42.61C37.81 42.61 41.45 45.59 42.58 50.49V51.99Z"/>
</svg>"##;

const STYLE: &str = r#"    :root { --bg: #f6f7f9; --fg: #0f172a; --muted: #475569; --card: #ffffff; --line: #d9dee6; --ok: #15803d; --bad: #b91c1c; --link: #1d4ed8; }
    @media (prefers-color-scheme: dark) {
      :root { --bg: #07080b; --fg: #f8fafc; --muted: #94a3b8; --card: #0f1116; --line: #232733; --ok: #4ade80; --bad: #f87171; --link: #93c5fd; }
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      min-height: 100vh;
      display: flex;
      align-items: center;
      justify-content: center;
      padding: 24px;
      background: var(--bg);
      color: var(--fg);
      font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", "Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans KR", Roboto, Arial, sans-serif;
      text-align: center;
    }
    main {
      width: 100%;
      max-width: 520px;
      padding: 40px 32px 32px;
      background: var(--card);
      border: 1px solid var(--line);
      border-radius: 16px;
      display: flex;
      flex-direction: column;
      align-items: center;
    }
    .logo { width: 72px; height: 72px; margin-bottom: 20px; }
    .logo svg { width: 100%; height: 100%; display: block; }
    h1, h2 { margin: 0 0 6px; line-height: 1.2; font-weight: 650; }
    h1 { font-size: 28px; color: @@HEADING@@; }
    h2 { font-size: 16px; color: var(--muted); font-weight: 600; }
    p { margin: 0; line-height: 1.7; color: var(--muted); font-size: 15px; }
    section.secondary { margin-top: 18px; }
    .reason {
      margin-top: 20px;
      width: 100%;
      padding: 12px 14px;
      border: 1px solid var(--line);
      border-radius: 10px;
      text-align: left;
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 13px;
      color: var(--fg);
      white-space: pre-wrap;
      word-break: break-word;
    }
    .reason span { display: block; margin-bottom: 4px; color: var(--muted); font-family: inherit; font-size: 12px; }"#;

pub const CONTENT_TYPE: &str = "text/html; charset=utf-8";

fn escape_html(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn render(success: bool, body_ko: &str, body_en: &str, reason: Option<&str>) -> String {
    let (title_ko, title_en) = if success { ("로그인 완료", "Sign-in complete") } else { ("로그인 실패", "Sign-in failed") };
    let sections = [("ko", title_ko, body_ko), ("en", title_en, body_en)]
        .iter()
        .enumerate()
        .map(|(index, (lang, title, body))| {
            let tag = if index == 0 { "h1" } else { "h2" };
            let class = if index == 0 { "primary" } else { "secondary" };
            format!(
                "<section lang=\"{lang}\" class=\"{class}\">\n      <{tag}>{}</{tag}>\n      <p>{}</p>\n    </section>",
                escape_html(title),
                escape_html(body)
            )
        })
        .collect::<Vec<_>>()
        .join("\n    ");
    // Node tests `reason` for truthiness: an empty reason shows no block.
    let reason_block =
        reason.filter(|r| !r.is_empty()).map(|r| format!("<div class=\"reason\"><span>사유 / Reason</span>{}</div>", escape_html(r))).unwrap_or_default();
    let document_title = escape_html(&format!("{title_ko} / {title_en} · EasyHub"));
    let style = STYLE.replace("@@HEADING@@", if success { "var(--ok)" } else { "var(--bad)" });
    format!(
        "<!doctype html>\n<html lang=\"ko\">\n<head>\n  <meta charset=\"utf-8\" />\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />\n  <meta name=\"color-scheme\" content=\"dark light\" />\n  <title>{document_title}</title>\n  <style>\n{style}\n  </style>\n</head>\n<body>\n  <main>\n    <div class=\"logo\">{LOGO_SVG}</div>\n    {sections}\n    {reason_block}\n  </main>\n</body>\n</html>"
    )
}

/// `oauthSuccessHtml(providerName)`.
pub fn success_html(provider: &str) -> String {
    render(
        true,
        &format!("{provider} 로그인이 완료되었습니다. 이 탭을 닫고 EasyHub로 돌아가 주세요."),
        &format!("You are signed in to {provider}. You can close this tab and return to EasyHub."),
        None,
    )
}

/// `oauthErrorHtml(reason)`.
pub fn error_html(reason: &str) -> String {
    render(false, "EasyHub로 돌아가 다시 시도해 주세요.", "Return to EasyHub and try again.", Some(reason))
}
