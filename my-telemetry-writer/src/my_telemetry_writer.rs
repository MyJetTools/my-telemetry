use std::{
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    time::Duration,
};

use rust_extensions::{
    date_time::DateTimeAsMicroseconds, Logger, MyTimer, MyTimerTick, RepeatTimerIteration,
    StrOrString,
};

use crate::{
    grpc_writer::GrpcClient,
    write_mode::{WriteMode, WriteModeKeeper},
    MyTelemetrySettings, TelemetryConnString,
};

/// A connection string which does not read is said so this often: the timer reads it
/// every second
const INVALID_CONN_STRING_REPORT_SECONDS: i64 = 60;

pub struct MyTelemetryWriter {
    telemetry_timer: Arc<TelemetryTimer>,
}

impl MyTelemetryWriter {
    pub fn new(
        app_name: impl Into<StrOrString<'static>>,
        settings: Arc<dyn MyTelemetrySettings + Send + Sync + 'static>,
    ) -> Self {
        Self {
            telemetry_timer: Arc::new(TelemetryTimer::new(settings, app_name.into())),
        }
    }

    pub fn start(&self, logger: Arc<dyn Logger + Send + Sync + 'static>) {
        if my_telemetry_core::TELEMETRY_INTERFACE.is_telemetry_set_up() {
            return;
        }

        my_telemetry_core::TELEMETRY_INTERFACE
            .writer_is_set
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let mut timer = MyTimer::new(Duration::from_secs(1), logger);
        timer.register_timer("TelemetryWriterTimer", self.telemetry_timer.clone());
        timer.start();
        println!("Telemetry writer is started");
    }
}

pub struct TelemetryTimer {
    settings: Arc<dyn MyTelemetrySettings + Send + Sync + 'static>,
    app_name: StrOrString<'static>,
    write_mode: Arc<WriteModeKeeper>,
    grpc_client: GrpcClient,
    /// Unix seconds
    invalid_conn_string_reported: AtomicI64,
}

impl TelemetryTimer {
    pub fn new(
        settings: Arc<dyn MyTelemetrySettings + Send + Sync + 'static>,
        app_name: StrOrString<'static>,
    ) -> Self {
        Self {
            app_name,
            write_mode: Arc::new(WriteModeKeeper::new()),
            grpc_client: GrpcClient::new(),
            settings,
            invalid_conn_string_reported: AtomicI64::new(0),
        }
    }

    /// Where the telemetry is written, as the settings say it now. `None` - it is not
    /// written: the settings give no url, or one which does not read - which is said,
    /// once a minute. Telemetry in a scope its service did not mean is worse than none.
    async fn get_conn_string(&self) -> Option<TelemetryConnString> {
        let conn_string = self.settings.get_telemetry_url().await?;

        match TelemetryConnString::parse(conn_string.as_str()) {
            Ok(conn_string) => Some(conn_string),
            Err(err) => {
                let now = DateTimeAsMicroseconds::now().unix_microseconds / 1_000_000;
                let reported = self.invalid_conn_string_reported.load(Ordering::Relaxed);

                if now - reported >= INVALID_CONN_STRING_REPORT_SECONDS {
                    self.invalid_conn_string_reported
                        .store(now, Ordering::Relaxed);

                    eprintln!("Telemetry is not written: {}", err);
                }

                None
            }
        }
    }

    async fn detect_write_mode(&self, url: &str) {
        if self.grpc_client.is_grpc(url).await {
            self.write_mode.set_write_mode(WriteMode::Grpc);
            return;
        }

        self.write_mode.set_write_mode(WriteMode::Http);
    }
}

#[async_trait::async_trait]
impl MyTimerTick for TelemetryTimer {
    async fn tick(&self) -> RepeatTimerIteration {
        let Some(conn_string) = self.get_conn_string().await else {
            let mut write_access = my_telemetry_core::TELEMETRY_INTERFACE
                .telemetry_collector
                .lock();
            write_access.clear_events();
            return RepeatTimerIteration::WithInterval;
        };

        let to_write = {
            let write_mode = self.write_mode.get_write_mode();

            if write_mode.is_unknown() {
                self.detect_write_mode(conn_string.url.as_str()).await;
            }

            let mut write_access = my_telemetry_core::TELEMETRY_INTERFACE
                .telemetry_collector
                .lock();

            write_access.get_events()
        };

        if to_write.is_none() {
            return RepeatTimerIteration::WithInterval;
        }

        let to_write = to_write.unwrap();

        match self.write_mode.get_write_mode() {
            WriteMode::Unknown => {
                println!("Somehow we are unknown where to write telemetry");
            }
            WriteMode::Grpc => {
                if !self
                    .grpc_client
                    .write_events(self.app_name.as_str(), &conn_string, to_write)
                    .await
                {
                    self.write_mode.set_write_mode(WriteMode::Unknown);
                }
            }
            WriteMode::Http => {
                if !crate::http_writer::write_as_http(
                    &conn_string,
                    self.app_name.as_str(),
                    to_write,
                )
                .await
                {
                    self.write_mode.set_write_mode(WriteMode::Unknown);
                }
            }
        }

        RepeatTimerIteration::WithInterval
    }
}
