use std::time::Duration;

use my_telemetry_core::TelemetryEvent;
use tokio::sync::Mutex;
use tonic::{transport::Channel, Request};

use crate::{
    writer_grpc::{telemetry_writer_client::TelemetryWriterClient, EventGrpcTag, TelemetryGrpcEvent},
    TelemetryConnString,
};

const GRPC_TIMEOUT: Duration = Duration::from_secs(3);

/// The metadata my-telemetry-server reads the product scope of the telemetry from
const PRODUCT_SCOPE_METADATA: &str = "scope";

pub struct GrpcClient {
    channel: Mutex<Option<TelemetryWriterClient<Channel>>>,
}

impl GrpcClient {
    pub fn new() -> Self {
        Self {
            channel: Mutex::new(None),
        }
    }

    pub async fn is_grpc(&self, url: &str) -> bool {
        let mut write_access = self.channel.lock().await;

        if let Some(channel) = write_access.as_mut() {
            return ping(channel).await;
        }

        let telemetry_client = create_channel(url.to_string()).await;

        if telemetry_client.is_none() {
            return false;
        }

        let mut telemetry_client = telemetry_client.unwrap();

        let result = ping(&mut telemetry_client).await;
        if result {
            *write_access = Some(telemetry_client);
        }

        return result;
    }

    pub async fn write_events(
        &self,
        service_name: &str,
        conn_string: &TelemetryConnString,
        to_write: Vec<TelemetryEvent>,
    ) -> bool {
        let mut write_access = self.channel.lock().await;

        if write_access.is_none() {
            let channel = create_channel(conn_string.url.clone()).await;
            if channel.is_none() {
                return false;
            }

            *write_access = channel;
        }

        let grpc_channel = write_access.as_mut().unwrap();

        let mut grpc_items = Vec::with_capacity(to_write.len());

        for item in to_write {
            grpc_items.push(TelemetryGrpcEvent {
                process_id: item.process_id,
                started_at: item.started,
                finished_at: item.finished,
                service_name: service_name.to_string(),
                event_data: item.data,
                success: item.success,
                fail: item.fail,
                tags: if let Some(tags) = item.tags {
                    tags.into_iter()
                        .map(|x| EventGrpcTag {
                            key: x.key,
                            value: x.value,
                        })
                        .collect()
                } else {
                    vec![]
                },
                no: item.no,
            });
        }

        let mut request = Request::new(futures::stream::iter(grpc_items));

        if let Some(product) = conn_string.product.as_deref() {
            // A product is a-z, 0-9, '-' and '_': it is always a value of metadata
            if let Ok(product) = product.parse() {
                request
                    .metadata_mut()
                    .insert(PRODUCT_SCOPE_METADATA, product);
            }
        }

        let future = grpc_channel.upload(request);

        let result = tokio::time::timeout(GRPC_TIMEOUT, future).await;

        if result.is_err() {
            println!("Error sending telemetry: Timeout");
            *write_access = None;
            return false;
        }

        let result = result.unwrap();

        if let Err(err) = result {
            println!("Error sending telemetry: {:?}", err);
            *write_access = None;
            return false;
        }

        true
    }
}

async fn create_channel(grpc_address: String) -> Option<TelemetryWriterClient<Channel>> {
    let grpc_channel = TelemetryWriterClient::connect(grpc_address);
    let result = tokio::time::timeout(GRPC_TIMEOUT, grpc_channel).await;

    if result.is_err() {
        return None;
    }

    let result = result.unwrap();

    if result.is_err() {
        return None;
    }

    let grpc_channel = result.unwrap();

    Some(grpc_channel)
}

async fn ping(channel: &mut TelemetryWriterClient<Channel>) -> bool {
    let feature = channel.ping(Request::new(()));

    let result = tokio::time::timeout(GRPC_TIMEOUT, feature).await;
    if result.is_err() {
        return false;
    }

    let result = result.unwrap();

    if result.is_err() {
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
    use tonic::transport::{server::TcpIncoming, Server};

    use crate::writer_grpc::telemetry_writer_server::{TelemetryWriter, TelemetryWriterServer};

    use super::*;

    /// What an upload came with: its `scope` and the number of each of its events
    type Upload = (Option<String>, Vec<u64>);

    struct TelemetryServer {
        uploads: UnboundedSender<Upload>,
    }

    #[tonic::async_trait]
    impl TelemetryWriter for TelemetryServer {
        async fn upload(
            &self,
            request: Request<tonic::Streaming<TelemetryGrpcEvent>>,
        ) -> Result<tonic::Response<()>, tonic::Status> {
            let scope = request
                .metadata()
                .get(PRODUCT_SCOPE_METADATA)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.to_string());

            let mut events = request.into_inner();
            let mut numbers = Vec::new();

            while let Some(event) = events.message().await? {
                numbers.push(event.no);
            }

            self.uploads.send((scope, numbers)).unwrap();

            Ok(tonic::Response::new(()))
        }

        async fn ping(&self, _: Request<()>) -> Result<tonic::Response<()>, tonic::Status> {
            Ok(tonic::Response::new(()))
        }
    }

    async fn start_server() -> (String, UnboundedReceiver<Upload>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());

        let (uploads, receiver) = unbounded_channel();

        tokio::spawn(
            Server::builder()
                .add_service(TelemetryWriterServer::new(TelemetryServer { uploads }))
                .serve_with_incoming(TcpIncoming::from(listener)),
        );

        (url, receiver)
    }

    fn event(no: u64) -> TelemetryEvent {
        TelemetryEvent {
            process_id: 1,
            started: 10,
            finished: 20,
            data: "GET /orders".to_string(),
            success: Some("ok".to_string()),
            fail: None,
            tags: None,
            no,
        }
    }

    async fn upload_and_get_what_came(product: Option<&str>) -> Upload {
        let (url, mut uploads) = start_server().await;

        let conn_string = TelemetryConnString {
            url,
            product: product.map(|product| product.to_string()),
        };

        let client = GrpcClient::new();
        assert!(client.is_grpc(conn_string.url.as_str()).await);
        assert!(
            client
                .write_events("my-service", &conn_string, vec![event(7), event(0)])
                .await
        );

        tokio::time::timeout(Duration::from_secs(5), uploads.recv())
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn the_product_is_sent_as_scope_metadata() {
        let (scope, events) = upload_and_get_what_came(Some("my-product")).await;

        assert_eq!(Some("my-product"), scope.as_deref());
        assert_eq!(2, events.len());
    }

    #[tokio::test]
    async fn no_product_no_scope_metadata() {
        let (scope, events) = upload_and_get_what_came(None).await;

        assert_eq!(None, scope);
        assert_eq!(2, events.len());
    }

    #[tokio::test]
    async fn the_number_of_each_event_is_sent() {
        let (_, numbers) = upload_and_get_what_came(None).await;

        // 0 - not numbered
        assert_eq!(vec![7, 0], numbers);
    }
}
