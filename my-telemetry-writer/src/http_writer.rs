use my_telemetry_core::TelemetryEvent;
use serde::*;

use crate::TelemetryConnString;

/// The header my-telemetry-server reads the product scope of the telemetry from
const PRODUCT_SCOPE_HEADER: &str = "scope";

pub async fn write_as_http(
    conn_string: &TelemetryConnString,
    app_name: &str,
    to_write: Vec<TelemetryEvent>,
) -> bool {
    let mut json_model = Vec::with_capacity(to_write.len());

    for itm in to_write {
        let tags = if let Some(tags_to_write) = itm.tags {
            let mut to_replace = Vec::new();
            for tag_to_write in tags_to_write {
                to_replace.push(TelemetryHttpTag {
                    key: tag_to_write.key,
                    value: tag_to_write.value,
                });
            }

            Some(to_replace)
        } else {
            None
        };

        let json_item = TelemetryHttpModel {
            process_id: itm.process_id,
            started: itm.started,
            ended: itm.finished,
            service_name: app_name.to_string(),
            event_data: itm.data,
            success: itm.success,
            fail: itm.fail,
            ip: None,
            tags,
            no: itm.no,
        };

        json_model.push(json_item);
    }

    let mut flurl = flurl::FlUrl::new(conn_string.url.as_str())
        .append_path_segment("api")
        .append_path_segment("add");

    if let Some(product) = conn_string.product.as_deref() {
        flurl = flurl.with_header(PRODUCT_SCOPE_HEADER, product);
    }

    let flurl = flurl
        .post(flurl::body::HttpRequestBody::as_json(&json_model))
        .await;

    if let Err(err) = flurl {
        println!("Can not write telemetry: {:?}", err);
        return false;
    }

    true
}

#[derive(Serialize)]
pub struct TelemetryHttpModel {
    #[serde(rename = "processId")]
    pub process_id: i64,
    #[serde(rename = "started")]
    pub started: i64,
    #[serde(rename = "ended")]
    pub ended: i64,
    #[serde(rename = "serviceName")]
    pub service_name: String,
    #[serde(rename = "eventData")]
    pub event_data: String,
    pub success: Option<String>,
    pub fail: Option<String>,
    pub ip: Option<String>,
    pub tags: Option<Vec<TelemetryHttpTag>>,
    /// The place of the event among the events of its process, from 1; 0 - not numbered
    pub no: u64,
}
#[derive(Serialize)]
pub struct TelemetryHttpTag {
    pub key: String,
    pub value: String,
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::{channel, Receiver},
        time::Duration,
    };

    use super::*;

    /// What a request came with: its first line, its headers - names in lower case - and
    /// its body
    struct HttpRequest {
        first_line: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl HttpRequest {
        fn header(&self, name: &str) -> Vec<&str> {
            self.headers
                .iter()
                .filter(|(header, _)| header == name)
                .map(|(_, value)| value.as_str())
                .collect()
        }
    }

    /// Takes one request and answers it
    fn start_server(listener: TcpListener) -> Receiver<HttpRequest> {
        let (sender, receiver) = channel();

        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();

            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];

            let head_len = loop {
                if let Some(pos) = request.windows(4).position(|itm| itm == b"\r\n\r\n") {
                    break pos + 4;
                }

                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0, "Request is over before its headers are");
                request.extend_from_slice(&buffer[..read]);
            };

            let head = std::str::from_utf8(&request[..head_len]).unwrap().to_string();

            let headers: Vec<(String, String)> = head
                .lines()
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_string()))
                .collect();

            let content_length = headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .map(|(_, value)| value.parse::<usize>().unwrap())
                .unwrap_or(0);

            while request.len() < head_len + content_length {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0, "Request is over before its body is");
                request.extend_from_slice(&buffer[..read]);
            }

            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();

            sender
                .send(HttpRequest {
                    first_line: head.lines().next().unwrap_or_default().to_string(),
                    headers,
                    body: String::from_utf8_lossy(&request[head_len..]).to_string(),
                })
                .unwrap();
        });

        receiver
    }

    async fn write_and_get_the_request(product: Option<&str>) -> HttpRequest {
        write_events_and_get_the_request(product, 0).await
    }

    async fn write_events_and_get_the_request(product: Option<&str>, no: u64) -> HttpRequest {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();

        let conn_string = TelemetryConnString {
            url: format!("http://{}", listener.local_addr().unwrap()),
            product: product.map(|product| product.to_string()),
        };

        let server = start_server(listener);

        let event = TelemetryEvent {
            process_id: 1,
            started: 10,
            finished: 20,
            data: "GET /orders".to_string(),
            success: Some("ok".to_string()),
            fail: None,
            tags: None,
            no,
        };

        assert!(write_as_http(&conn_string, "my-service", vec![event]).await);

        server.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    #[tokio::test]
    async fn the_product_is_sent_as_scope_header() {
        let request = write_and_get_the_request(Some("my-product")).await;

        assert_eq!(vec!["my-product"], request.header(PRODUCT_SCOPE_HEADER));

        assert!(
            request.first_line.starts_with("POST /api/add "),
            "{}",
            request.first_line
        );
        assert!(request.body.contains("\"serviceName\":\"my-service\""), "{}", request.body);
    }

    #[tokio::test]
    async fn no_product_no_scope_header() {
        let request = write_and_get_the_request(None).await;

        assert!(request.header(PRODUCT_SCOPE_HEADER).is_empty());
        assert!(request.first_line.starts_with("POST /api/add "));
    }

    #[tokio::test]
    async fn the_number_of_the_event_is_in_its_json() {
        let request = write_events_and_get_the_request(None, 7).await;
        assert!(request.body.contains("\"no\":7"), "{}", request.body);

        // 0 - not numbered
        let request = write_events_and_get_the_request(None, 0).await;
        assert!(request.body.contains("\"no\":0"), "{}", request.body);
    }
}
