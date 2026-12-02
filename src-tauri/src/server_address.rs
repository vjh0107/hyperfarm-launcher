use std::net::IpAddr;
use std::time::Duration;

use serde::Deserialize;

use crate::http::Http;

pub const CLOUDFLARE_DNS: &str = "https://cloudflare-dns.com/dns-query";
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
const SRV: u16 = 33;

#[derive(Deserialize)]
struct DnsAnswer {
    #[serde(rename = "Answer", default)]
    answer: Vec<DnsRecord>,
}

#[derive(Deserialize)]
struct DnsRecord {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

// 게임은 SRV 를 시스템 DNS 에 묻고, 공유기가 SRV 에 답하지 못하면 아무 기록 없이 SRV 없는 이름의 25565 로 가서
// "응답 없음" 으로 끝난다. 그래서 런처가 DNS-over-HTTPS 로 풀어 둔 주소를 넘기고, 풀지 못하면 게임이 묻게 둔다
pub async fn resolve(http: &Http, endpoint: &str, server: &str) -> String {
    if server.contains(':') || server.parse::<IpAddr>().is_ok() {
        return server.to_string();
    }
    match lookup(http, endpoint, server).await {
        Ok(Some(address)) => {
            log::info!("Resolved the SRV record of {server} to {address}");
            address
        }
        Ok(None) => {
            log::info!("{server} has no SRV record; the game connects to it as it is");
            server.to_string()
        }
        Err(error) => {
            log::warn!(
                "Could not look up the SRV record of {server}; the game looks it up itself: {error}"
            );
            server.to_string()
        }
    }
}

async fn lookup(
    http: &Http,
    endpoint: &str,
    server: &str,
) -> Result<Option<String>, reqwest::Error> {
    let answer = http
        .client()
        .get(format!("{endpoint}?name=_minecraft._tcp.{server}&type=SRV"))
        .header(reqwest::header::ACCEPT, "application/dns-json")
        .timeout(LOOKUP_TIMEOUT)
        .send()
        .await?
        .error_for_status()?
        .json::<DnsAnswer>()
        .await?;
    Ok(nearest(&answer.answer))
}

fn nearest(records: &[DnsRecord]) -> Option<String> {
    records
        .iter()
        .filter(|record| record.kind == SRV)
        .filter_map(|record| target(&record.data))
        .min_by_key(|(priority, _)| *priority)
        .map(|(_, address)| address)
}

fn target(data: &str) -> Option<(u16, String)> {
    let mut fields = data.split_whitespace();
    let priority = fields.next()?.parse::<u16>().ok()?;
    let _weight = fields.next()?;
    let port = fields.next()?.parse::<u16>().ok()?;
    let host = fields.next()?;
    let host = host.strip_suffix('.').unwrap_or(host);
    (!host.is_empty()).then(|| (priority, format!("{host}:{port}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header, method, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::resolve;
    use crate::http::Http;

    #[tokio::test]
    async fn connects_to_the_target_with_the_lowest_priority() {
        let dns = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("name", "_minecraft._tcp.hyperf.kr"))
            .and(query_param("type", "SRV"))
            .and(header("accept", "application/dns-json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Status": 0,
                "Answer": [
                    {"name": "_minecraft._tcp.hyperf.kr", "type": 5, "data": "elsewhere.hyperf.kr."},
                    {"name": "_minecraft._tcp.hyperf.kr", "type": 33, "data": "10 5 25566 backup.hyperf.kr."},
                    {"name": "_minecraft._tcp.hyperf.kr", "type": 33, "data": "unreadable"},
                    {"name": "_minecraft._tcp.hyperf.kr", "type": 33, "data": "0 5 25565 tcpshield.hyperf.kr."}
                ]
            })))
            .expect(1)
            .mount(&dns)
            .await;

        assert_eq!(
            resolve(&Http::new(), &dns.uri(), "hyperf.kr").await,
            "tcpshield.hyperf.kr:25565"
        );
    }

    #[tokio::test]
    async fn leaves_an_address_with_a_port_or_an_ip_alone() {
        let dns = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&dns)
            .await;

        for server in ["hyperf.kr:25566", "127.0.0.1", "::1", "[::1]:25565"] {
            assert_eq!(resolve(&Http::new(), &dns.uri(), server).await, server);
        }
    }

    #[tokio::test]
    async fn hands_the_server_over_as_it_is_when_the_lookup_gives_nothing() {
        let failing = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&failing)
            .await;
        let missing = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Status": 3})))
            .mount(&missing)
            .await;
        let unreachable = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", listener.local_addr().unwrap())
        };

        for endpoint in [failing.uri(), missing.uri(), unreachable] {
            assert_eq!(
                resolve(&Http::new(), &endpoint, "hyperf.kr").await,
                "hyperf.kr"
            );
        }
    }
}
