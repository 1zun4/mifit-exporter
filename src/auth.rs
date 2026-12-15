use crate::error::{Error, Result};
use md5::{Digest, Md5};
use reqwest::Client;
use reqwest::cookie::Jar;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE, USER_AGENT};
use reqwest::redirect::Policy;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt::{self, Debug, Formatter};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use url::Url;
use uuid::Uuid;

const LOGIN_PREFIX: &[u8] = b"&&&START&&&";
const ZEPP_OAUTH_URL: &str = "https://account.xiaomi.com/oauth2/authorize?_json=true&client_id=428135909242707968&pt=1&redirect_uri=https://api-mifit-cn.huami.com/huami.health.loginview.do&response_type=code";
const SERVICE_LOGIN_AUTH2_URL: &str = "https://account.xiaomi.com/pass/serviceLoginAuth2";
const ZEPP_LOGIN_URL: &str = "https://account.zepp.com/v2/client/login";
const DEFAULT_HOST: &str = "api-mifit.zepp.com";

#[derive(Clone)]
pub struct Session {
    pub user_id: String,
    pub app_token: String,
    pub host: String,
    pub xiaomi_token: Option<String>,
    pub device_id: String,
}

impl Debug for Session {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("user_id", &self.user_id)
            .field("app_token", &"<redacted>")
            .field("host", &self.host)
            .field("has_xiaomi_token", &self.xiaomi_token.is_some())
            .finish()
    }
}

impl Session {
    pub fn from_token(
        token: &str,
        host: Option<String>,
        xiaomi_token: Option<String>,
        device_id: Option<String>,
    ) -> Result<Self> {
        let (user_id, app_token) = token.split_once(':').ok_or(Error::InvalidToken)?;
        if user_id.is_empty() || app_token.is_empty() {
            return Err(Error::InvalidToken);
        }
        Ok(Self {
            user_id: user_id.to_owned(),
            app_token: app_token.to_owned(),
            host: host.unwrap_or_else(|| DEFAULT_HOST.to_owned()),
            xiaomi_token,
            device_id: device_id.unwrap_or_else(random_device_id),
        })
    }

    pub fn token_pair(&self) -> String {
        format!("{}:{}", self.user_id, self.app_token)
    }
}

pub fn random_device_id() -> String {
    Uuid::new_v4().simple().to_string()[..16].to_owned()
}

fn strip_mi_prefix(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(LOGIN_PREFIX).unwrap_or(bytes)
}

fn md5_upper(password: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(password.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for byte in digest {
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

fn extract_cookie(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    for raw in headers.get_all(SET_COOKIE) {
        if let Ok(value) = raw.to_str()
            && let Some(rest) = value.strip_prefix(&prefix)
        {
            let token = rest.split(';').next().unwrap_or_default();
            if !token.is_empty() {
                return Some(token.to_owned());
            }
        }
    }
    None
}

fn extract_oauth_code(location: &str) -> Option<String> {
    let url = Url::parse(location).ok()?;
    let host = url.host_str().unwrap_or_default();
    if !host.contains("huami") {
        return None;
    }
    url.query_pairs()
        .find_map(|(k, v)| (k == "code" && !v.is_empty()).then(|| v.into_owned()))
}

async fn follow_for_oauth_code(
    start_url: &str,
    initial_cookie: Option<&str>,
) -> Result<(Option<String>, Option<String>, Option<String>)> {
    let jar = Arc::new(Jar::default());
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .cookie_provider(Arc::clone(&jar))
        .redirect(Policy::none())
        .build()?;

    let mut url = Url::parse(start_url)?;
    let mut pass_token = None;
    let mut mi_user_id = None;
    let mut oauth_code = None;

    for hop in 0..15 {
        let mut req = client.get(url.clone()).header(USER_AGENT, "Android-6.14.0");
        if hop == 0
            && let Some(cookie) = initial_cookie
        {
            req = req.header(COOKIE, cookie);
        }
        let resp = req.send().await?;
        let headers = resp.headers().clone();
        if let Some(v) = extract_cookie(&headers, "passToken") {
            pass_token = Some(v);
        }
        if let Some(v) = extract_cookie(&headers, "userId") {
            mi_user_id = Some(v);
        }
        let Some(loc) = headers
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
        else {
            break;
        };
        if let Some(code) = extract_oauth_code(&loc) {
            oauth_code = Some(code);
            break;
        }
        url = url.join(&loc)?;
    }
    Ok((oauth_code, mi_user_id, pass_token))
}

async fn exchange_zepp_code(
    client: &Client,
    oauth_code: &str,
    country: &str,
    xiaomi_token: Option<String>,
    device_id: String,
) -> Result<Session> {
    let device_uuid = Uuid::new_v4().to_string();
    let form = [
        ("app_name", "com.xiaomi.hm.health"),
        ("app_version", "6.14.0"),
        ("code", oauth_code),
        ("country_code", country),
        ("device_id", device_uuid.as_str()),
        ("device_model", "phone"),
        ("dn", DEFAULT_HOST),
        ("grant_type", "request_token"),
        ("third_name", "xiaomi-hm-mifit"),
    ];
    let resp = client.post(ZEPP_LOGIN_URL).form(&form).send().await?;
    let payload: ZeppLoginResponse = resp.json().await?;
    let Some(token_info) = payload.token_info else {
        return Err(Error::Auth(payload.result.unwrap_or_else(|| {
            "missing token_info from Zepp login".to_owned()
        })));
    };
    if token_info.app_token.is_empty() || token_info.user_id.is_empty() {
        return Err(Error::Auth("empty token returned by Zepp login".to_owned()));
    }
    let host = payload
        .domains
        .iter()
        .find(|d| d.host.contains("mifit") || d.cnames.iter().any(|c| c.contains("api-mifit")))
        .or_else(|| payload.domains.first())
        .map(|d| d.host.clone())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| DEFAULT_HOST.to_owned());

    Ok(Session {
        user_id: token_info.user_id,
        app_token: token_info.app_token,
        host,
        xiaomi_token,
        device_id,
    })
}

pub async fn login_with_xiaomi_token(
    client: &Client,
    xiaomi_token: &str,
    device_id: Option<String>,
    country: &str,
) -> Result<Session> {
    let (mi_user_id, pass_token) = xiaomi_token.split_once(':').ok_or(Error::InvalidToken)?;
    let dev = device_id.unwrap_or_else(random_device_id);
    let cookie_header = format!("userId={mi_user_id}; passToken={pass_token}; deviceId={dev}");

    let no_redirect = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(Policy::none())
        .build()?;

    let resp = no_redirect
        .get(ZEPP_OAUTH_URL)
        .header(COOKIE, &cookie_header)
        .send()
        .await?;

    let direct_loc = resp
        .headers()
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = resp.bytes().await?;

    let mut oauth_code = direct_loc.as_deref().and_then(extract_oauth_code);
    if oauth_code.is_none() && !body.is_empty() {
        let authz: OAuthAuthorizeResponse = serde_json::from_slice(strip_mi_prefix(&body))?;
        let resp2 = no_redirect
            .get(&authz.data.oauth_login_url)
            .header(COOKIE, &cookie_header)
            .send()
            .await?;
        let body2 = resp2.bytes().await?;
        let res2: ServiceLoginResponse = serde_json::from_slice(strip_mi_prefix(&body2))?;
        if let Some(loc) = res2.location.filter(|l| !l.is_empty()) {
            let (code, _, _) = follow_for_oauth_code(&loc, Some(&cookie_header)).await?;
            oauth_code = code;
        }
    }

    let Some(code) = oauth_code else {
        return Err(Error::Auth(
            "Xiaomi token refresh did not yield an OAuth code".to_owned(),
        ));
    };

    exchange_zepp_code(client, &code, country, Some(xiaomi_token.to_owned()), dev).await
}

pub async fn login_with_credentials<F>(
    client: &Client,
    username: &str,
    password: &str,
    device_id: Option<String>,
    country: &str,
    mut prompt_code: F,
) -> Result<Session>
where
    F: FnMut(&str) -> Result<String>,
{
    let dev = device_id.unwrap_or_else(random_device_id);

    let resp0 = client.get(ZEPP_OAUTH_URL).send().await?;
    let body0 = resp0.bytes().await?;
    let authz: OAuthAuthorizeResponse = serde_json::from_slice(strip_mi_prefix(&body0))?;

    let resp1 = client.get(&authz.data.oauth_login_url).send().await?;
    let body1 = resp1.bytes().await?;
    let res1: ServiceLoginResponse = serde_json::from_slice(strip_mi_prefix(&body1))?;

    let hash = md5_upper(password);
    let form = [
        ("_json", "true"),
        ("hash", hash.as_str()),
        ("sid", res1.sid.as_deref().unwrap_or_default()),
        ("callback", res1.callback.as_deref().unwrap_or_default()),
        ("_sign", res1.sign.as_deref().unwrap_or_default()),
        ("qs", res1.qs.as_deref().unwrap_or_default()),
        ("user", username),
    ];

    let resp2 = client
        .post(SERVICE_LOGIN_AUTH2_URL)
        .header(COOKIE, format!("deviceId={dev}"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .form(&form)
        .send()
        .await?;
    let body2 = resp2.bytes().await?;
    let res2: ServiceLoginResponse = serde_json::from_slice(strip_mi_prefix(&body2))?;

    let location = if let Some(loc) = res2.location.filter(|l| !l.is_empty()) {
        loc
    } else if let Some(notif) = res2.notification_url.filter(|u| !u.is_empty()) {
        complete_two_factor(client, &notif, &dev, &mut prompt_code).await?
    } else {
        return Err(Error::Auth(
            res2.desc
                .or_else(|| res2.code.map(|c| format!("code {c}")))
                .unwrap_or_else(|| "credentials rejected".to_owned()),
        ));
    };

    let (oauth_code, mi_user_id, pass_token) = follow_for_oauth_code(&location, None).await?;
    let xiaomi_token = match (mi_user_id, pass_token) {
        (Some(uid), Some(pt)) => Some(format!("{uid}:{pt}")),
        _ => None,
    };

    if let Some(code) = oauth_code {
        return exchange_zepp_code(client, &code, country, xiaomi_token, dev).await;
    }
    if let Some(token) = xiaomi_token {
        return login_with_xiaomi_token(client, &token, Some(dev), country).await;
    }
    Err(Error::Auth(
        "could not obtain Zepp Life OAuth code".to_owned(),
    ))
}

async fn complete_two_factor<F>(
    client: &Client,
    notification_url: &str,
    device_id: &str,
    prompt_code: &mut F,
) -> Result<String>
where
    F: FnMut(&str) -> Result<String>,
{
    let list_url = notification_url.replace("/fe/service/identity/authStart", "/identity/list");
    let resp = client.get(&list_url).send().await?;
    let id_session = extract_cookie(resp.headers(), "identity_session")
        .ok_or_else(|| Error::Auth("missing identity_session cookie".to_owned()))?;
    let body = resp.bytes().await?;
    let list: IdentityListResponse = serde_json::from_slice(strip_mi_prefix(&body))?;

    let kind = match list.flag {
        8 => "Email",
        4 => "Phone",
        other => {
            return Err(Error::Auth(format!(
                "unsupported Xiaomi verification challenge (flag={other})"
            )));
        }
    };

    let info_url = format!(
        "https://account.xiaomi.com/identity/auth/verify{kind}?_flag={}&_json=true",
        list.flag
    );
    let info_resp = client
        .get(&info_url)
        .header(COOKIE, format!("identity_session={id_session}"))
        .send()
        .await?;
    let info_body = info_resp.bytes().await?;
    let info: VerifyInfoResponse = serde_json::from_slice(strip_mi_prefix(&info_body))?;
    let target = info
        .masked_email
        .or(info.masked_phone)
        .unwrap_or_else(|| kind.to_owned());

    let send_url = format!("https://account.xiaomi.com/identity/auth/send{kind}Ticket");
    let send_resp = client
        .post(&send_url)
        .header(COOKIE, format!("identity_session={id_session}"))
        .form(&[("_json", "true"), ("icode", ""), ("retry", "0")])
        .send()
        .await?;
    let send_body = send_resp.bytes().await?;
    let sent: SendTicketResponse = serde_json::from_slice(strip_mi_prefix(&send_body))?;
    if sent.code != 0 {
        return Err(Error::Auth(sent.desc.unwrap_or_else(|| {
            format!("failed to send verification code ({})", sent.code)
        })));
    }

    let ticket = prompt_code(&target)?;
    let flag_str = list.flag.to_string();
    let verify_url = format!("https://account.xiaomi.com/identity/auth/verify{kind}");
    let verify_resp = client
        .post(&verify_url)
        .header(
            COOKIE,
            format!("identity_session={id_session}; deviceId={device_id}"),
        )
        .form(&[
            ("_flag", flag_str.as_str()),
            ("ticket", ticket.trim()),
            ("trust", "true"),
            ("_json", "true"),
        ])
        .send()
        .await?;
    let verify_body = verify_resp.bytes().await?;
    let verified: VerifyResultResponse = serde_json::from_slice(strip_mi_prefix(&verify_body))?;
    verified.location.filter(|l| !l.is_empty()).ok_or_else(|| {
        Error::Auth(
            verified
                .desc
                .unwrap_or_else(|| "2FA verification rejected".to_owned()),
        )
    })
}

pub fn save_env(path: &Path, session: &Session) -> Result<()> {
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    if path.exists() {
        for line in fs::read_to_string(path)?.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, value)) = trimmed.split_once('=') {
                entries.insert(key.trim().to_owned(), value.trim().to_owned());
            }
        }
    }
    entries.insert("MIFIT_TOKEN".to_owned(), session.token_pair());
    entries.insert("MIFIT_HOST".to_owned(), session.host.clone());
    entries.insert("MIFIT_DEVICE_ID".to_owned(), session.device_id.clone());
    if let Some(xiaomi_token) = &session.xiaomi_token {
        entries.insert("MIFIT_XIAOMI_TOKEN".to_owned(), xiaomi_token.clone());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("env.tmp");
    let mut content = String::new();
    for (k, v) in entries {
        content.push_str(&k);
        content.push('=');
        content.push_str(&v);
        content.push('\n');
    }
    fs::write(&tmp, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(tmp, path)?;
    Ok(())
}

#[derive(Deserialize)]
struct OAuthAuthorizeResponse {
    data: OAuthAuthorizeData,
}

#[derive(Deserialize)]
struct OAuthAuthorizeData {
    #[serde(rename = "oauthLoginUrl")]
    oauth_login_url: String,
}

#[derive(Deserialize)]
struct ServiceLoginResponse {
    code: Option<i64>,
    desc: Option<String>,
    sid: Option<String>,
    callback: Option<String>,
    #[serde(rename = "_sign")]
    sign: Option<String>,
    qs: Option<String>,
    location: Option<String>,
    #[serde(rename = "notificationUrl")]
    notification_url: Option<String>,
}

#[derive(Deserialize)]
struct IdentityListResponse {
    flag: i64,
}

#[derive(Deserialize)]
struct VerifyInfoResponse {
    #[serde(rename = "maskedEmail")]
    masked_email: Option<String>,
    #[serde(rename = "maskedPhone")]
    masked_phone: Option<String>,
}

#[derive(Deserialize)]
struct SendTicketResponse {
    code: i64,
    desc: Option<String>,
}

#[derive(Deserialize)]
struct VerifyResultResponse {
    location: Option<String>,
    desc: Option<String>,
}

#[derive(Deserialize)]
struct ZeppLoginResponse {
    result: Option<String>,
    token_info: Option<ZeppTokenInfo>,
    #[serde(default)]
    domains: Vec<ZeppDomain>,
}

#[derive(Deserialize)]
struct ZeppTokenInfo {
    #[serde(default)]
    app_token: String,
    #[serde(default)]
    user_id: String,
}

#[derive(Deserialize)]
struct ZeppDomain {
    #[serde(default)]
    host: String,
    #[serde(default)]
    cnames: Vec<String>,
}
