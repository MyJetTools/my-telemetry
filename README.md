

## Tracking timer events

```rust


 async fn timer_tick(){
   let my_telemetry_tracker =
        my_telemetry::MyTelemetryContext::track_timer_duration("timer-name")
            .add_tag("client_id", client_id);


    call_function(parameter1, parameter2, &my_telemetry_tracker.my_telemetry);

 }
 


 fn call_function(parameter1: int64, parameter2: int64, my_telemetry: &MyTelemetry){
    // implement me
 }


```

## Where the telemetry is written

`my-telemetry-writer` asks the settings of the service where to write - `MyTelemetrySettings::get_telemetry_url` - once a second. What it is given is either the url of my-telemetry-server, its gRPC port or its HTTP one:

```
http://my-telemetry:8888
```

or a connection string - `key=value` pairs split by `;`:

```
url=http://my-telemetry:8888;product=my-product
```

| Key | |
|---|---|
| `url` | my-telemetry-server. Required. |
| `product` | The product scope the server keeps the telemetry of the service in: `a-z`, `0-9`, `-` and `_`, 64 characters at most. It is trimmed and lower-cased. Without it the telemetry goes to the default scope of the server. |

- The keys are read in any case. **A key the library does not know is skipped**, so a connection string can carry what a later version - or something else which reads the same string - is given.
- The product is sent with every upload as `scope`: gRPC metadata of `TelemetryWriter.Upload`, a header of `POST /api/add`. No product - nothing is sent.
- A product which is not a name of one is refused: the telemetry is not written, and the service says so to its console once a minute. The server would put it into its default scope without a word.
- `None` from the settings - the telemetry is not written.
