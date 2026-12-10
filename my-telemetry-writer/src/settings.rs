#[async_trait::async_trait]
pub trait MyTelemetrySettings {
    /// Where the telemetry is written. Either the url of my-telemetry-server -
    /// `http://my-telemetry:8888` - or a connection string which names the url and what
    /// goes with it: `url=http://my-telemetry:8888;product=my-product`. See
    /// [`TelemetryConnString`]. `None` - the telemetry is not written.
    async fn get_telemetry_url(&self) -> Option<String>;
}

const MAX_PRODUCT_LEN: usize = 64;

/// What [`MyTelemetrySettings::get_telemetry_url`] gives, read.
///
/// A connection string is `key=value` pairs split by `;`, the keys in any case:
///
/// - `url` - my-telemetry-server, gRPC or HTTP. Required.
/// - `product` - the product scope the server keeps the telemetry of the service in:
///   `a-z`, `0-9`, `-` and `_`, 64 characters at most. Without it the telemetry goes to
///   the default scope of the server.
///
/// A key this version does not know is skipped, so a string can carry what a later
/// version - or something else which reads the same string - is given.
///
/// A value which is not a connection string - `http://my-telemetry:8888` - is the url.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryConnString {
    pub url: String,
    pub product: Option<String>,
}

impl TelemetryConnString {
    pub fn parse(src: &str) -> Result<Self, String> {
        let src = src.trim();

        if !is_conn_string(src) {
            if src.is_empty() {
                return Err("The url of telemetry is empty".to_string());
            }

            return Ok(Self {
                url: src.to_string(),
                product: None,
            });
        }

        let mut url = None;
        let mut product = None;

        for pair in src.split(';') {
            // Only the first `=` separates: a url may carry its own
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };

            let value = value.trim();

            match key.trim().to_ascii_lowercase().as_str() {
                "url" => url = Some(value),
                "product" => product = parse_product(value)?,
                // Not a key of this version: not its business
                _ => {}
            }
        }

        match url {
            Some(url) if !url.is_empty() => Ok(Self {
                url: url.to_string(),
                product,
            }),
            _ => Err("There is no url in the telemetry connection string".to_string()),
        }
    }
}

/// A connection string starts with a key: its first `=` comes before any `://`. In a url
/// the scheme comes first - `http://host/?a=b` - or there is no `=` at all.
fn is_conn_string(src: &str) -> bool {
    match (src.find('='), src.find("://")) {
        (Some(equals), Some(scheme)) => equals < scheme,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The product is sent as the name of the product scope. my-telemetry-server trims the
/// name, turns it to lower case and puts the telemetry of a name which is not a-z, 0-9,
/// '-' and '_' into its default scope without a word - so such a name is refused here,
/// where the one who wrote it reads about it. An empty one is no product.
fn parse_product(value: &str) -> Result<Option<String>, String> {
    let product = value.trim().to_lowercase();

    if product.is_empty() {
        return Ok(None);
    }

    let is_valid = product.len() <= MAX_PRODUCT_LEN
        && product
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');

    if !is_valid {
        return Err(format!(
            "Invalid product '{}' of the telemetry connection string. Product must be a-z, 0-9, '-' and '_', {} characters at most",
            value, MAX_PRODUCT_LEN
        ));
    }

    Ok(Some(product))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> TelemetryConnString {
        TelemetryConnString::parse(src).unwrap()
    }

    #[test]
    fn a_plain_url_is_the_url() {
        for url in [
            "http://my-telemetry:8888",
            "https://my-telemetry.domain.com",
            "my-telemetry:8888",
            // Its `=` comes after the scheme: not a key
            "http://my-telemetry:8888/?a=b;c=d",
        ] {
            let result = parse(url);
            assert_eq!(url, result.url);
            assert_eq!(None, result.product);
        }

        assert_eq!("http://my-telemetry:8888", parse("  http://my-telemetry:8888 \n").url);
    }

    #[test]
    fn a_connection_string_names_the_url_and_the_product() {
        let result = parse("url=http://my-telemetry:8888;product=my-product_1");

        assert_eq!("http://my-telemetry:8888", result.url);
        assert_eq!(Some("my-product_1"), result.product.as_deref());

        // In any order, the keys in any case, spaces around, a `;` at the end
        let result = parse(" Product = my-product ; URL = http://my-telemetry:8888 ; ");

        assert_eq!("http://my-telemetry:8888", result.url);
        assert_eq!(Some("my-product"), result.product.as_deref());

        // Only the first `=` of a pair separates
        assert_eq!("http://host/?a=b", parse("url=http://host/?a=b").url);
    }

    #[test]
    fn the_product_is_trimmed_and_lower_cased() {
        let result = parse("url=http://my-telemetry:8888;product= My-Product ");
        assert_eq!(Some("my-product"), result.product.as_deref());
    }

    #[test]
    fn no_product_is_the_default_scope_of_the_server() {
        assert_eq!(None, parse("url=http://my-telemetry:8888").product);
        assert_eq!(None, parse("url=http://my-telemetry:8888;product=").product);
        assert_eq!(None, parse("url=http://my-telemetry:8888;product= ;").product);
    }

    #[test]
    fn a_key_which_is_not_known_is_skipped() {
        let result = parse(
            "url=http://my-telemetry:8888;apikey=abc=def;product=my-product;timeout=10;not-a-pair",
        );

        assert_eq!("http://my-telemetry:8888", result.url);
        assert_eq!(Some("my-product"), result.product.as_deref());
    }

    #[test]
    fn a_product_which_is_not_one_is_refused() {
        for product in ["my product", "../etc", "мой-продукт", &"a".repeat(65)] {
            let result =
                TelemetryConnString::parse(&format!("url=http://my-telemetry:8888;product={}", product));

            let err = result.unwrap_err();
            assert!(err.contains("Invalid product"), "{}", err);
        }

        parse(&format!("url=http://my-telemetry:8888;product={}", "a".repeat(64)));
    }

    #[test]
    fn a_connection_string_without_a_url_is_refused() {
        for src in ["product=my-product", "url=;product=my-product", "url= ", ""] {
            assert!(TelemetryConnString::parse(src).is_err(), "'{}'", src);
        }
    }
}
