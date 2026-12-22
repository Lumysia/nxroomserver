use std::collections::HashMap;
use std::sync::Mutex;

pub const BODY_LIMIT: usize = 64 << 20;

pub struct Request {
    pub host: String,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub struct Reply {
    pub code: u16,
    pub mime: String,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn empty(code: u16) -> Self {
        Self {
            code,
            mime: String::new(),
            body: Vec::new(),
        }
    }

    pub fn mime(&self) -> &str {
        if self.mime.is_empty() {
            "application/octet-stream"
        } else {
            &self.mime
        }
    }
}

#[derive(Default)]
pub struct Files {
    held: Mutex<HashMap<String, Option<Vec<u8>>>>,
}

impl Files {
    pub fn expect(&self, token: &str) {
        crate::sync::lock(&self.held).insert(token.to_string(), None);
    }

    pub fn put(&self, token: &str, body: Vec<u8>) {
        crate::sync::lock(&self.held).insert(token.to_string(), Some(body));
    }

    pub fn get(&self, token: &str) -> Option<Vec<u8>> {
        crate::sync::lock(&self.held).get(token).cloned().flatten()
    }

    pub fn remove(&self, token: &str) {
        crate::sync::lock(&self.held).remove(token);
    }

    fn upload(&self, token: &str, body: Vec<u8>) -> bool {
        let mut held = crate::sync::lock(&self.held);
        match held.get_mut(token) {
            Some(slot) => {
                *slot = Some(body);
                true
            }
            None => false,
        }
    }
}

fn form_file(content_type: &str, body: &[u8]) -> Option<Vec<u8>> {
    let boundary = content_type.split("boundary=").nth(1)?.trim_matches('"');
    let marker = format!("--{boundary}").into_bytes();
    let find = |from: usize, needle: &[u8]| {
        body[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|at| at + from)
    };
    let mut at = find(0, &marker)?;
    let mut last = None;
    loop {
        let start = at + marker.len();
        let Some(next) = find(start, &marker) else {
            break;
        };
        let part = &body[start..next];
        let head_end = part.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&part[..head_end]).to_ascii_lowercase();
        let content = part[head_end + 4..]
            .strip_suffix(b"\r\n")
            .unwrap_or(&part[head_end + 4..]);
        if head.contains("name=\"file\"") || head.contains("filename=") {
            return Some(content.to_vec());
        }
        last = Some(content.to_vec());
        at = next;
    }
    last
}

fn files(files: &Files, request: Request, token: &str) -> Reply {
    match request.method.as_str() {
        "GET" => match files.get(token) {
            Some(body) => Reply {
                code: 200,
                mime: String::new(),
                body,
            },
            None => Reply::empty(404),
        },
        "PUT" | "POST" => {
            let body = if request.content_type.starts_with("multipart/form-data") {
                form_file(&request.content_type, &request.body)
            } else {
                Some(request.body)
            };
            match body.map(|body| files.upload(token, body)) {
                Some(true) => Reply::empty(200),
                Some(false) => Reply::empty(404),
                None => Reply::empty(400),
            }
        }
        _ => Reply::empty(405),
    }
}

fn describe(request: &Request) {
    if !log::log_enabled!(log::Level::Debug) {
        return;
    }
    let headers: Vec<String> = request
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {}", value.chars().take(48).collect::<String>()))
        .collect();
    let shown = &request.body[..request.body.len().min(2048)];
    let body = match std::str::from_utf8(shown) {
        Ok(text) => text.to_string(),
        Err(_) => shown.iter().map(|b| format!("{b:02x}")).collect(),
    };
    log::debug!(
        "{} {} [{}] {} bytes: {body}",
        request.method,
        request.path,
        headers.join("; "),
        request.body.len()
    );
}

pub fn answer(npln: &crate::npln::Npln, request: Request) -> Option<Reply> {
    describe(&request);
    if request.host.ends_with(crate::titles::animal_crossing::HOST) {
        return Some(npln.islands.answer(&npln.signer, &npln.keeper, &request));
    }
    use crate::npln::services::ugcstore::ATTACHMENT_PATH;
    use crate::services::OBJECT_PATH;
    if let Some(token) = request.path.strip_prefix(OBJECT_PATH) {
        let token = token.to_string();
        return Some(files(&npln.files, request, &token));
    }
    let token = request.path.strip_prefix(ATTACHMENT_PATH)?.to_string();
    Some(
        match (request.method.as_str(), token.strip_prefix("upload/")) {
            ("PUT" | "POST", Some(upload)) => {
                if npln.upload(upload, &request.content_type, request.body) {
                    Reply::empty(200)
                } else {
                    Reply::empty(404)
                }
            }
            ("GET", None) => match npln.attachment(&token) {
                Some((mime, body)) => Reply {
                    code: 200,
                    mime,
                    body,
                },
                None => Reply::empty(404),
            },
            _ => Reply::empty(405),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_upload_stores_its_file_part() {
        let files = Files::default();
        files.expect("t1");
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"key\"\r\n\r\nt1\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\n\x01\x02\r\n\x03\r\n--XX--\r\n";
        let request = |method: &str| Request {
            host: String::new(),
            method: method.into(),
            path: String::new(),
            headers: Vec::new(),
            content_type: "multipart/form-data; boundary=XX".into(),
            body: body.to_vec(),
        };
        assert_eq!(super::files(&files, request("POST"), "t1").code, 200);
        assert_eq!(files.get("t1").unwrap(), b"\x01\x02\r\n\x03");
        assert_eq!(super::files(&files, request("POST"), "t2").code, 404);
        assert_eq!(super::files(&files, request("GET"), "t1").body.len(), 5);
    }
}
