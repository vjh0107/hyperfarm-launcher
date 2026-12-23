use std::path::{Path, PathBuf};
use std::time::Duration;

use md5::Md5;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::io::AsyncReadExt;

use super::download::{DownloadTask, Downloader, Progress, etag, io_error, move_into_place};
use super::with_query;
use crate::error::LauncherError;

const STAGING: &str = "hyperfarm-server-pack.zip";
const RECORD: &str = "hyperfarm-server-pack.json";
// 게임서버가 차례로 뜨는 몇 분 동안은 팩이 계속 덮일 수 있다. 그동안 실행을 붙들지 않게 두 번만 더 묻고, 그래도 어긋나면
// 접속할 때 서버가 보내는 것을 받는다
const REFETCH_WAITS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(4)];

// 서버가 접속 때 보내는 리소스팩을 클라이언트의 내려받기 캐시에 미리 둔다. 클라이언트는 downloads/<팩 UUID>/<SHA-1> 에
// 해시가 맞는 파일이 있으면 받지 않고, CraftEngine 은 팩 UUID 를 SHA-1 16진 문자열의 UUID.nameUUIDFromBytes 로 정한다
pub struct ServerPack {
    url: String,
    downloads: PathBuf,
}

pub struct PendingServerPack {
    pub task: DownloadTask,
    version: String,
}

struct Published {
    version: String,
    size: Option<u64>,
    etag: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    url: String,
    version: String,
    sha1: String,
}

impl ServerPack {
    pub fn new(url: &str, game_directory: &Path) -> Self {
        Self {
            url: url.into(),
            downloads: game_directory.join("downloads"),
        }
    }

    pub async fn prepare(&self, client: &reqwest::Client) -> Option<PendingServerPack> {
        let published = self.published(client).await?;
        if self.current(&published.version).await {
            return None;
        }
        self.forget().await;
        // 게임서버는 팩을 한 경로에 덮어쓰고 플레이어에게는 서명 쿼리가 붙은 주소를 준다. 쿼리 없는 주소는 Cloudflare 가
        // 엣지에 담아 두어 덮어쓴 뒤에도 옛 팩을 내주므로(2026-11-20 운영), 판마다 다른 쿼리를 붙여 받는다
        let query = hex::encode(&Sha1::digest(published.version.as_bytes())[..8]);
        Some(self.pending(published, &query).await)
    }

    // 받은 팩이 HEAD 로 읽은 것과 어긋났을 때 HEAD 부터 다시 한다. 엣지는 어긋난 팩을 그 판의 주소에 담아 두므로
    // (2026-12-17 운영) 판이 그대로여도 처음 쓰는 쿼리로 받는다
    pub async fn refetch(
        &self,
        client: &reqwest::Client,
        downloader: &Downloader,
        progress: Progress,
    ) -> Option<PendingServerPack> {
        for wait in REFETCH_WAITS {
            tokio::time::sleep(wait).await;
            let published = self.published(client).await?;
            let pending = self.pending(published, &unused_query()).await;
            let fetched = downloader
                .fetch_all(
                    std::slice::from_ref(&pending.task),
                    &self.downloads,
                    progress.clone(),
                )
                .await;
            match fetched {
                Ok(outdated) if outdated.is_empty() => return Some(pending),
                Ok(_) => {}
                Err(error) => {
                    log::warn!(
                        "Could not fetch the server resource pack again: {}",
                        error.message
                    );
                    return None;
                }
            }
        }
        log::warn!("The server resource pack kept changing; leaving it to the server");
        None
    }

    async fn published(&self, client: &reqwest::Client) -> Option<Published> {
        let probe = with_query(&self.url, &unused_query());
        let response = match client.head(probe).send().await {
            Ok(response) if response.status().is_success() => response,
            Ok(response) => {
                log::warn!("The server resource pack answered {}", response.status());
                self.forget().await;
                return None;
            }
            Err(error) => {
                log::warn!("Could not reach the server resource pack: {error}");
                self.forget().await;
                return None;
            }
        };
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        // HEAD 응답은 본문이 없어 content_length() 가 0 을 줄 때가 있다
        let size = header(reqwest::header::CONTENT_LENGTH).parse::<u64>().ok();
        let etag_header = header(reqwest::header::ETAG);
        // 게임서버 파드마다 같은 팩을 다시 올려 Last-Modified 는 바뀌어도 ETag 는 그대로다. ETag 가 있으면 그것만 본다
        let changed_at = if etag_header.is_empty() {
            header(reqwest::header::LAST_MODIFIED)
        } else {
            String::new()
        };
        let version = format!("{etag_header}|{changed_at}|{}", size.unwrap_or_default());
        Some(Published {
            version,
            size,
            etag: etag(&response),
        })
    }

    async fn pending(&self, published: Published, query: &str) -> PendingServerPack {
        let staging = self.downloads.join(STAGING);
        let _ = tokio::fs::remove_file(&staging).await;
        let address = with_query(&self.url, query);
        PendingServerPack {
            task: DownloadTask::new(&address, staging, published.size, None)
                .optional()
                .overwritable(published.etag),
            version: published.version,
        }
    }

    pub async fn finish(&self, pending: PendingServerPack) -> Result<(), LauncherError> {
        if !tokio::fs::try_exists(&pending.task.target)
            .await
            .unwrap_or(false)
        {
            return Ok(());
        }
        let sha1 = file_sha1(&pending.task.target)
            .await
            .map_err(io_error(&pending.task.target))?;
        let target = cached_path(&self.downloads, &sha1);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(io_error(parent))?;
        }
        move_into_place(&pending.task.target, &target)
            .await
            .map_err(io_error(&target))?;
        let record = Record {
            url: self.url.clone(),
            version: pending.version,
            sha1,
        };
        let record_file = self.downloads.join(RECORD);
        let json =
            serde_json::to_vec(&record).map_err(|error| io_error(&record_file)(error.into()))?;
        tokio::fs::write(&record_file, json)
            .await
            .map_err(io_error(&record_file))
    }

    // 모드는 기록이 가리키는 팩을 게임을 켤 때 싣는다. 새 판을 받지 못한 채 기록을 남기면 Minecraft 판이 바뀐 날
    // 옛 판의 셰이더를 실어 화면이 검게 멈춘다(2026-12-17 26.4 운영). 기록이 없으면 접속 때 서버가 팩을 보낸다
    async fn forget(&self) {
        let record_file = self.downloads.join(RECORD);
        match tokio::fs::remove_file(&record_file).await {
            Ok(()) => log::info!("Dropped the record of the old server resource pack"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => log::warn!(
                "Could not drop the record of the old server resource pack at {}: {error}",
                record_file.display()
            ),
        }
    }

    async fn current(&self, version: &str) -> bool {
        let Ok(bytes) = tokio::fs::read(self.downloads.join(RECORD)).await else {
            return false;
        };
        let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
            return false;
        };
        record.url == self.url
            && record.version == version
            && tokio::fs::try_exists(cached_path(&self.downloads, &record.sha1))
                .await
                .unwrap_or(false)
    }
}

fn unused_query() -> String {
    format!("{:x}", rand::random::<u64>())
}

fn cached_path(downloads: &Path, sha1: &str) -> PathBuf {
    downloads.join(pack_uuid(sha1)).join(sha1)
}

fn pack_uuid(sha1: &str) -> String {
    let mut bytes: [u8; 16] = Md5::digest(sha1.as_bytes()).into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

async fn file_sha1(path: &Path) -> std::io::Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha1::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const PACK: &[u8] = b"hyperfarm pack";
    const PACK_SHA1: &str = "1f6faacd7258e2ae66e83548508f253dc727c3b8";
    const PACK_DIRECTORY: &str = "72d639c0-26a5-33d1-8d38-6185d72b0087";

    async fn serve(etag: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", etag))
            .mount(&server)
            .await;
        server
    }

    async fn download(pending: &PendingServerPack) {
        tokio::fs::create_dir_all(pending.task.target.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&pending.task.target, PACK).await.unwrap();
    }

    #[tokio::test]
    async fn fetches_past_an_edge_that_still_holds_the_old_pack() {
        use wiremock::matchers::query_param_is_missing;

        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("ETag", "\"new\"")
                    .set_body_bytes(PACK),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param_is_missing("v"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(b"old hyperfarm pack, larger".as_slice()),
            )
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(PACK))
            .mount(&server)
            .await;
        let game = tempfile::tempdir().unwrap();
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());

        let pending = pack.prepare(&reqwest::Client::new()).await.unwrap();
        Downloader::new(reqwest::Client::new())
            .fetch_all(
                std::slice::from_ref(&pending.task),
                game.path(),
                std::sync::Arc::new(|_, _, _| {}),
            )
            .await
            .unwrap();
        pack.finish(pending).await.unwrap();

        let placed = game
            .path()
            .join("downloads")
            .join(PACK_DIRECTORY)
            .join(PACK_SHA1);
        assert_eq!(std::fs::read(placed).unwrap(), PACK);
    }

    #[tokio::test]
    async fn places_the_pack_where_the_client_looks_for_the_server_pack() {
        let server = serve("\"a\"").await;
        let game = tempfile::tempdir().unwrap();
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());

        let pending = pack.prepare(&reqwest::Client::new()).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();

        let placed = game
            .path()
            .join("downloads")
            .join(PACK_DIRECTORY)
            .join(PACK_SHA1);
        assert_eq!(std::fs::read(placed).unwrap(), PACK);
    }

    #[tokio::test]
    async fn skips_the_download_until_the_pack_changes() {
        let game = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let first = serve("\"a\"").await;
        let url = format!("{}/pack.zip", first.uri());
        let pack = ServerPack::new(&url, game.path());
        let pending = pack.prepare(&client).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();

        assert!(pack.prepare(&client).await.is_none());

        first.reset().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"b\""))
            .mount(&first)
            .await;
        assert!(pack.prepare(&client).await.is_some());
    }

    #[tokio::test]
    async fn keeps_the_pack_that_was_uploaded_again_with_the_same_content() {
        let server = MockServer::start().await;
        let head = |modified: &str| {
            Mock::given(method("HEAD")).respond_with(
                ResponseTemplate::new(200)
                    .insert_header("ETag", "\"a\"")
                    .insert_header("Last-Modified", modified),
            )
        };
        head("Fri, 20 Nov 2026 05:31:59 GMT").mount(&server).await;
        let game = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());
        let pending = pack.prepare(&client).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();

        server.reset().await;
        head("Fri, 20 Nov 2026 06:47:50 GMT").mount(&server).await;

        assert!(pack.prepare(&client).await.is_none());
    }

    #[tokio::test]
    async fn downloads_again_when_the_client_removed_the_cached_pack() {
        let server = serve("\"a\"").await;
        let game = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());
        let pending = pack.prepare(&client).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();

        std::fs::remove_dir_all(game.path().join("downloads").join(PACK_DIRECTORY)).unwrap();

        assert!(pack.prepare(&client).await.is_some());
    }

    #[tokio::test]
    async fn forgets_the_old_pack_when_the_new_one_could_not_be_fetched() {
        let game = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let server = serve("\"a\"").await;
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());
        let pending = pack.prepare(&client).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();
        let record = game.path().join("downloads").join(RECORD);
        assert!(record.exists());

        server.reset().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(200).insert_header("ETag", "\"b\""))
            .mount(&server)
            .await;
        let pending = pack.prepare(&client).await.unwrap();
        pack.finish(pending).await.unwrap();

        assert!(!record.exists());
    }

    #[tokio::test]
    async fn forgets_the_old_pack_when_the_server_cannot_say_which_is_current() {
        let game = tempfile::tempdir().unwrap();
        let client = reqwest::Client::new();
        let server = serve("\"a\"").await;
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());
        let pending = pack.prepare(&client).await.unwrap();
        download(&pending).await;
        pack.finish(pending).await.unwrap();

        server.reset().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        assert!(pack.prepare(&client).await.is_none());
        assert!(!game.path().join("downloads").join(RECORD).exists());
    }

    #[tokio::test]
    async fn leaves_the_pack_to_the_server_when_it_is_not_published() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let game = tempfile::tempdir().unwrap();
        let pack = ServerPack::new(&format!("{}/pack.zip", server.uri()), game.path());

        assert!(pack.prepare(&reqwest::Client::new()).await.is_none());
    }
}
