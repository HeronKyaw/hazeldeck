use std::ffi::c_void;

use windows::Win32::Networking::WinInet::{
    INTERNET_FLAG_RELOAD, INTERNET_OPEN_TYPE_PRECONFIG, InternetCloseHandle, InternetOpenUrlW,
    InternetOpenW, InternetReadFile,
};
use windows::core::{HSTRING, PCWSTR};

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/HeronKyaw/hazeldeck/releases/latest";
pub const RELEASES_WEB_URL: &str = "https://github.com/HeronKyaw/hazeldeck/releases/latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate { current: String },
    UpdateAvailable { latest: String, url: String },
}

pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split('-').next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = &json[start..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in after_colon[1..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

/// Checks GitHub Releases API for a newer version of HazelDeck using native WinInet.
pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckResult, String> {
    let body = fetch_https_text(RELEASES_API_URL)?;
    let tag = extract_json_string_field(&body, "tag_name")
        .ok_or_else(|| "GitHub release response missing tag_name".to_string())?;
    let html_url = extract_json_string_field(&body, "html_url")
        .unwrap_or_else(|| RELEASES_WEB_URL.to_string());

    if is_newer_version(&tag, current_version) {
        Ok(UpdateCheckResult::UpdateAvailable {
            latest: tag,
            url: html_url,
        })
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current: current_version.to_string(),
        })
    }
}

fn fetch_https_text(url: &str) -> Result<String, String> {
    let agent = HSTRING::from("HazelDeck-Updater/1.0");
    let url_h = HSTRING::from(url);
    let headers = HSTRING::from("Accept: application/vnd.github+json\r\n");

    unsafe {
        let internet = InternetOpenW(
            PCWSTR(agent.as_ptr()),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if internet.is_null() {
            return Err("InternetOpenW failed".to_string());
        }

        let handle = InternetOpenUrlW(
            internet,
            PCWSTR(url_h.as_ptr()),
            Some(headers.as_wide()),
            INTERNET_FLAG_RELOAD,
            0,
        );
        if handle.is_null() {
            let _ = InternetCloseHandle(internet);
            return Err("Could not reach GitHub Releases".to_string());
        }

        let mut buf = Vec::with_capacity(8192);
        let mut chunk = [0u8; 4096];
        loop {
            let mut read: u32 = 0;
            let ok = InternetReadFile(
                handle,
                chunk.as_mut_ptr() as *mut c_void,
                chunk.len() as u32,
                &mut read,
            );
            if ok.is_err() || read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read as usize]);
            if buf.len() > 256 * 1024 {
                break;
            }
        }

        let _ = InternetCloseHandle(handle);
        let _ = InternetCloseHandle(internet);

        String::from_utf8(buf).map_err(|e| format!("invalid UTF-8 response: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("v1.1.0", "1.0.0"));
        assert!(is_newer_version("1.0.1", "1.0.0"));
        assert!(!is_newer_version("v1.0.0", "1.0.0"));
        assert!(!is_newer_version("v0.9.9", "1.0.0"));
    }

    #[test]
    fn extracts_tag_and_url_from_github_release_json() {
        let sample = r#"{"tag_name": "v1.2.0", "html_url": "https://github.com/HeronKyaw/hazeldeck/releases/tag/v1.2.0"}"#;
        assert_eq!(
            extract_json_string_field(sample, "tag_name").as_deref(),
            Some("v1.2.0")
        );
        assert_eq!(
            extract_json_string_field(sample, "html_url").as_deref(),
            Some("https://github.com/HeronKyaw/hazeldeck/releases/tag/v1.2.0")
        );
    }
}
