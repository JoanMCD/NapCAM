//! Optional ONVIF helper: find cameras in the network (WS-Discovery) and read their
//! stream addresses (GetProfiles / GetStreamUri). Cameras can always be entered by hand.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Device {
    pub xaddr: String,
    pub name: String,
    pub host: String,
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub uri: String,
}

pub fn discover(wait: Duration) -> Result<Vec<Device>, String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_millis(200))).map_err(|e| e.to_string())?;
    let _ = sock.set_multicast_ttl_v4(2);
    let id = uuid_like();
    let probe = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><e:Envelope xmlns:e="http://www.w3.org/2003/05/soap-envelope" xmlns:w="http://schemas.xmlsoap.org/ws/2004/08/addressing" xmlns:d="http://schemas.xmlsoap.org/ws/2005/04/discovery" xmlns:dn="http://www.onvif.org/ver10/network/wsdl"><e:Header><w:MessageID>uuid:{id}</w:MessageID><w:To e:mustUnderstand="true">urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To><w:Action e:mustUnderstand="true">http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</w:Action></e:Header><e:Body><d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types></d:Probe></e:Body></e:Envelope>"#
    );
    for _ in 0..2 {
        sock.send_to(probe.as_bytes(), "239.255.255.250:3702").map_err(|e| e.to_string())?;
    }
    let mut out: Vec<Device> = Vec::new();
    let end = Instant::now() + wait;
    let mut buf = vec![0u8; 65535];
    while Instant::now() < end {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => {
                let xml = String::from_utf8_lossy(&buf[..n]).to_string();
                let xaddrs = tag_values(&xml, "XAddrs");
                let Some(x) = xaddrs.first().and_then(|s| s.split_whitespace().find(|a| !a.contains("[")).map(|s| s.to_string())) else {
                    continue;
                };
                let scopes = tag_values(&xml, "Scopes").join(" ");
                let name = scope_value(&scopes, "name")
                    .or_else(|| scope_value(&scopes, "hardware"))
                    .unwrap_or_else(|| "ONVIF-Kamera".into());
                if !out.iter().any(|d| d.xaddr == x) {
                    out.push(Device { xaddr: x, name, host: from.ip().to_string() });
                }
            }
            Err(_) => continue,
        }
    }
    Ok(out)
}

fn scope_value(scopes: &str, key: &str) -> Option<String> {
    let pat = format!("onvif://www.onvif.org/{key}/");
    scopes.split_whitespace().find_map(|s| s.strip_prefix(&pat)).map(|v| crate::stream::percent_decode(v).replace('_', " "))
}

/// Values of all elements with this local name (any namespace prefix).
pub fn tag_values(xml: &str, local: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find('<') {
        let start = pos + i + 1;
        let Some(rel_end) = xml[start..].find('>') else { break };
        let tag = &xml[start..start + rel_end];
        pos = start + rel_end + 1;
        if tag.starts_with('/') || tag.starts_with('?') || tag.ends_with('/') {
            continue;
        }
        let name = tag.split_whitespace().next().unwrap_or("");
        let lname = name.rsplit(':').next().unwrap_or(name);
        if lname == local {
            let close = format!("</{name}>");
            if let Some(ci) = xml[pos..].find(&close) {
                out.push(xml[pos..pos + ci].trim().to_string());
            }
        }
    }
    out
}

/// The raw XML blocks of elements with this local name (including attributes).
fn blocks<'a>(xml: &'a str, local: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find('<') {
        let start = pos + i + 1;
        let Some(rel_end) = xml[start..].find('>') else { break };
        let tag = &xml[start..start + rel_end];
        pos = start + rel_end + 1;
        if tag.starts_with('/') {
            continue;
        }
        let name = tag.split_whitespace().next().unwrap_or("");
        let lname = name.rsplit(':').next().unwrap_or(name);
        if lname == local {
            let close = format!("</{name}>");
            if let Some(ci) = xml[pos..].find(&close) {
                out.push((tag, &xml[pos..pos + ci]));
                pos += ci;
            }
        }
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let pat = format!("{name}=\"");
    let i = tag.find(&pat)? + pat.len();
    let j = tag[i..].find('"')?;
    Some(tag[i..i + j].to_string())
}

fn uuid_like() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let h = sha1_bytes(&t.to_le_bytes());
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

fn sha1_bytes(data: &[u8]) -> Vec<u8> {
    use sha1::Digest;
    let mut h = sha1::Sha1::new();
    h.update(data);
    h.finalize().to_vec()
}

fn security_header(user: &str, pass: &str, clock_offset: i64) -> String {
    use base64::Engine;
    if user.is_empty() {
        return String::new();
    }
    let now = chrono::Utc::now() + chrono::Duration::seconds(clock_offset);
    let created = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let nonce = sha1_bytes(format!("{}{}", uuid_like(), now.timestamp_nanos_opt().unwrap_or(0)).as_bytes())[..16].to_vec();
    let mut d = nonce.clone();
    d.extend_from_slice(created.as_bytes());
    d.extend_from_slice(pass.as_bytes());
    let digest = base64::engine::general_purpose::STANDARD.encode(sha1_bytes(&d));
    let nonce_b64 = base64::engine::general_purpose::STANDARD.encode(&nonce);
    format!(
        r#"<s:Header><Security s:mustUnderstand="1" xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd"><UsernameToken><Username>{}</Username><Password Type="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordDigest">{digest}</Password><Nonce EncodingType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary">{nonce_b64}</Nonce><Created xmlns="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd">{created}</Created></UsernameToken></Security></s:Header>"#,
        xml_escape(user)
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn soap(url: &str, body: &str, user: &str, pass: &str, offset: i64) -> Result<String, String> {
    let env = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope" xmlns:tds="http://www.onvif.org/ver10/device/wsdl" xmlns:trt="http://www.onvif.org/ver10/media/wsdl" xmlns:tt="http://www.onvif.org/ver10/schema">{}<s:Body>{body}</s:Body></s:Envelope>"#,
        security_header(user, pass, offset)
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(crate::stream::tls_config())
        .timeout_global(Some(Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent
        .post(url)
        .header("Content-Type", "application/soap+xml; charset=utf-8")
        .send(env.as_bytes())
        .map_err(|e| e.to_string())?;
    let code = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    if code == 401 || text.contains("NotAuthorized") {
        return Err("Anmeldung abgelehnt (Benutzer/Passwort prüfen)".into());
    }
    if code >= 400 {
        let reason = tag_values(&text, "Text").into_iter().next().unwrap_or_default();
        return Err(format!("ONVIF-Fehler {code} {reason}"));
    }
    Ok(text)
}

fn camera_clock_offset(xaddr: &str) -> i64 {
    let Ok(xml) = soap(xaddr, "<tds:GetSystemDateAndTime/>", "", "", 0) else { return 0 };
    let Some((_, utc)) = blocks(&xml, "UTCDateTime").into_iter().next() else { return 0 };
    let num = |k: &str| tag_values(utc, k).first().and_then(|v| v.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(s)) = (num("Year"), num("Month"), num("Day"), num("Hour"), num("Minute"), num("Second")) else {
        return 0;
    };
    use chrono::TimeZone;
    match chrono::Utc.with_ymd_and_hms(y as i32, mo as u32, d as u32, h as u32, mi as u32, s as u32).single() {
        Some(cam) => (cam - chrono::Utc::now()).num_seconds(),
        None => 0,
    }
}

/// Read all stream profiles of a device.
pub fn get_profiles(xaddr: &str, user: &str, pass: &str) -> Result<Vec<Profile>, String> {
    let offset = camera_clock_offset(xaddr);
    let caps = soap(xaddr, r#"<tds:GetCapabilities><tds:Category>Media</tds:Category></tds:GetCapabilities>"#, user, pass, offset)?;
    let media = blocks(&caps, "Media")
        .into_iter()
        .find_map(|(_, b)| tag_values(b, "XAddr").into_iter().next())
        .unwrap_or_else(|| xaddr.to_string());
    let profiles_xml = soap(&media, "<trt:GetProfiles/>", user, pass, offset)?;
    let mut out = Vec::new();
    for (tag, body) in blocks(&profiles_xml, "Profiles") {
        let Some(token) = attr(tag, "token") else { continue };
        let name = tag_values(body, "Name").into_iter().next().unwrap_or_else(|| token.clone());
        let (mut w, mut h) = (0, 0);
        if let Some((_, enc)) = blocks(body, "VideoEncoderConfiguration").into_iter().next() {
            if let Some((_, res)) = blocks(enc, "Resolution").into_iter().next() {
                w = tag_values(res, "Width").first().and_then(|v| v.parse().ok()).unwrap_or(0);
                h = tag_values(res, "Height").first().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }
        let req = format!(
            r#"<trt:GetStreamUri><trt:StreamSetup><tt:Stream>RTP-Unicast</tt:Stream><tt:Transport><tt:Protocol>RTSP</tt:Protocol></tt:Transport></trt:StreamSetup><trt:ProfileToken>{}</trt:ProfileToken></trt:GetStreamUri>"#,
            xml_escape(&token)
        );
        match soap(&media, &req, user, pass, offset) {
            Ok(x) => {
                if let Some(uri) = tag_values(&x, "Uri").into_iter().next() {
                    out.push(Profile { name, width: w, height: h, uri: uri.replace("&amp;", "&") });
                }
            }
            Err(e) => log::warn!("GetStreamUri {token}: {e}"),
        }
    }
    if out.is_empty() {
        return Err("Keine Streams gefunden".into());
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.width * p.height));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags() {
        let x = r#"<a:Env><b:Uri>rtsp://x/1</b:Uri><tt:Profiles token="p1" fixed="true"><tt:Name>Main</tt:Name></tt:Profiles></a:Env>"#;
        assert_eq!(tag_values(x, "Uri"), vec!["rtsp://x/1"]);
        let b = blocks(x, "Profiles");
        assert_eq!(attr(b[0].0, "token").as_deref(), Some("p1"));
        assert_eq!(tag_values(b[0].1, "Name"), vec!["Main"]);
    }
}
