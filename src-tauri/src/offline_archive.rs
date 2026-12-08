//! Byte-range reader for the VersaTiles v02 container. Tile indices are row-major.
use reqwest::{header, Client, StatusCode};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io::Read,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::Duration,
};
use tokio::{sync::watch, task::JoinSet};

pub const SOURCE: &str = "https://download.versatiles.org/osm-vector/osm-vector.versatiles";
pub const MAX_RANGE: u64 = 512 * 1024;
const MAX_INDEX: u64 = 1024 * 1024;
const SMALL_RANGE: u64 = 16 * 1024;
const MIN_RANGE: u64 = 4 * 1024;
const MAX_REQUESTS: u64 = 4800;
const INDEX_CACHE_BLOCKS: usize = 20;
pub const PARALLEL_REQUESTS: usize = 4;
const BAD_FORMAT: &str = "Неподдерживаемый или повреждённый архив VersaTiles.";
pub const CANCELLED: &str = "Загрузка отменена.";

#[derive(Clone, Copy)]
pub struct Tile {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub offset: u64,
    pub length: u64,
}

pub type Coordinate = (u8, u32, u32);
pub type Batch = (u64, u64, Vec<Tile>);

struct CachedIndex {
    revision: String,
    offset: u64,
    length: u64,
    bytes: Arc<Vec<u8>>,
}

static INDEX_CACHE: LazyLock<Mutex<VecDeque<CachedIndex>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

pub struct Archive {
    client: Client,
    total: u64,
    pub revision: String,
    pub compression: u8,
    range_limit: AtomicU64,
    requests: AtomicU64,
    index: Vec<u8>,
}

fn int(data: &[u8]) -> u64 {
    data.iter()
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

pub fn decode(bytes: &[u8], compression: u8, limit: u64) -> Result<Vec<u8>, String> {
    let input: Box<dyn Read> = match compression {
        0 => Box::new(bytes),
        1 => Box::new(flate2::read::GzDecoder::new(bytes)),
        2 => Box::new(brotli::Decompressor::new(bytes, 4096)),
        _ => return Err(BAD_FORMAT.into()),
    };
    let mut decoded = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut decoded)
        .map_err(|_| BAD_FORMAT.to_string())?;
    if decoded.len() as u64 > limit {
        return Err(BAD_FORMAT.into());
    }
    Ok(decoded)
}

async fn request(
    client: &Client,
    offset: u64,
    length: u64,
    snapshot: Option<(u64, &str)>,
) -> Result<(Vec<u8>, u64, String), String> {
    let end = offset
        .checked_add(length)
        .filter(|_| (1..=MAX_INDEX).contains(&length))
        .and_then(|end| end.checked_sub(1))
        .ok_or(BAD_FORMAT)?;
    let range = format!("{offset}-{end}");
    let mut request = client
        .get(SOURCE)
        .header(header::RANGE, format!("bytes={range}"))
        .header(header::ACCEPT_ENCODING, "identity");
    // On connections that stall with longer responses, finish each small
    // range on its own connection instead of reusing a stalled HTTP/1 pool.
    if length <= SMALL_RANGE {
        request = request.header(header::CONNECTION, "close");
    }
    if let Some((_, etag)) = snapshot {
        request = request.header(header::IF_MATCH, etag);
    }
    let mut response = match request.send().await {
        Ok(response) => response,
        Err(failure) if (failure.is_timeout() || failure.is_connect() || failure.is_request()) && snapshot.is_some() => {
            // No headers arrived. The caller can retry this pinned range at
            // a smaller size under the same request and cancellation budget.
            let (total, revision) = snapshot.ok_or(BAD_FORMAT)?;
            return Ok((Vec::new(), total, revision.to_owned()));
        }
        Err(failure) => return Err(network_error(failure)),
    };
    if response.status() == StatusCode::PRECONDITION_FAILED {
        return Err("Исходный архив обновился. Повторите загрузку.".into());
    }
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(format!(
            "Сервер VersaTiles не отдал часть архива (HTTP {}).",
            response.status().as_u16()
        ));
    }
    let total = response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix(&format!("bytes {range}/")))
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|total| *total > end)
        .ok_or("Сервер вернул другой диапазон архива.")?;
    let etag = response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.starts_with('"') && value.ends_with('"'))
        .ok_or("Сервер не указал версию архива.")?
        .to_owned();
    if snapshot.is_some_and(|(size, version)| size != total || version != etag) {
        return Err("Исходный архив обновился. Повторите загрузку.".into());
    }
    if response.content_length().is_some_and(|size| size != length) {
        return Err("Сервер вернул другой размер части архива.".into());
    }
    let mut bytes = Vec::with_capacity(length as usize);
    loop {
        match tokio::time::timeout(Duration::from_secs(2), response.chunk()).await {
            Ok(Ok(Some(chunk))) if bytes.len() + chunk.len() <= length as usize => {
                bytes.extend_from_slice(&chunk)
            }
            Ok(Ok(Some(_))) => return Err("Сервер вернул другой размер части архива.".into()),
            // Return the authenticated prefix. Only the exact remaining
            // offsets of this same archive revision will be requested again.
            _ => break,
        }
    }
    Ok((bytes, total, etag))
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Сервер карты отвечает слишком медленно. Повторите загрузку.".into()
    } else {
        format!(
            "Не удалось прочитать данные VersaTiles. Проверьте подключение. ({})",
            error.without_url()
        )
    }
}

pub async fn cancellable<T>(
    stop: &mut watch::Receiver<bool>,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if *stop.borrow() {
        return Err(CANCELLED.into());
    }
    tokio::select! {
        biased;
        _ = stop.changed() => Err(CANCELLED.into()),
        result = work => result,
    }
}

impl Archive {
    pub async fn open() -> Result<Self, String> {
        let client = Client::builder()
            .user_agent(concat!("PhotoRoll/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(network_error)?;
        let (header, total, revision) = request(&client, 0, 66, None).await?;
        if header.len() != 66
            || &header[..15] != b"versatiles_v02\x20"
            || header[15] > 2
            || header[16] > 8
            || header[17] < 14
        {
            return Err(BAD_FORMAT.into());
        }
        let mut archive = Self {
            client,
            total,
            revision,
            compression: header[15],
            index: Vec::new(),
            range_limit: AtomicU64::new(MAX_RANGE),
            requests: AtomicU64::new(1),
        };
        let packed_index = archive
            .range(int(&header[50..58]), int(&header[58..66]))
            .await?;
        let index = decode(&packed_index, 2, 1024 * 1024)?;
        if index.len() % 33 != 0 {
            return Err(BAD_FORMAT.into());
        }
        archive.index = index;
        Ok(archive)
    }

    pub async fn range(&self, offset: u64, length: u64) -> Result<Vec<u8>, String> {
        if !(1..=MAX_INDEX).contains(&length)
            || offset
                .checked_add(length)
                .is_none_or(|end| end > self.total)
        {
            return Err(BAD_FORMAT.into());
        }
        let mut bytes = Vec::with_capacity(length as usize);
        let mut empty_reads = 0;
        while (bytes.len() as u64) < length {
            if self.requests.fetch_add(1, Ordering::Relaxed) >= MAX_REQUESTS {
                return Err(
                    "Для этой области нужно слишком много запросов. Выберите меньшую область."
                        .into(),
                );
            }
            let received = bytes.len() as u64;
            let limit = self.range_limit.load(Ordering::Relaxed);
            let size = (length - received).min(limit);
            let (part, _, _) = request(
                &self.client,
                offset + received,
                size,
                Some((self.total, &self.revision)),
            )
            .await?;
            if (part.len() as u64) < size {
                self.range_limit
                    .fetch_min((limit / 2).clamp(MIN_RANGE, SMALL_RANGE), Ordering::Relaxed);
            }
            empty_reads = if part.is_empty() { empty_reads + 1 } else { 0 };
            if empty_reads >= 3 {
                return Err(
                    "Соединение прервалось во время чтения карты. Повторите загрузку.".into(),
                );
            }
            bytes.extend_from_slice(&part);
        }
        Ok(bytes)
    }

    pub async fn plan(
        self: &Arc<Self>,
        coordinates: Vec<Coordinate>,
        stop: &mut watch::Receiver<bool>,
        progress: impl Fn(usize, usize),
    ) -> Result<Vec<Tile>, String> {
        let mut blocks = BTreeMap::<Coordinate, Vec<Coordinate>>::new();
        for (z, x, y) in coordinates {
            blocks
                .entry((z, x / 256, y / 256))
                .or_default()
                .push((z, x, y));
        }
        let mut selected = Vec::new();
        for block in self.index.chunks_exact(33) {
            let key = (block[0], int(&block[1..5]) as u32, int(&block[5..9]) as u32);
            let Some(coordinates) = blocks.remove(&key) else {
                continue;
            };
            selected.push((block, coordinates));
        }
        let total = selected.len();
        progress(0, total);
        let mut selected = selected.into_iter();
        let mut requests = JoinSet::new();
        let mut tiles = Vec::new();
        for done in 1..=total {
            while requests.len() < PARALLEL_REQUESTS {
                let Some((block, coordinates)) = selected.next() else {
                    break;
                };
                let archive = self.clone();
                let block: [u8; 33] = block.try_into().map_err(|_| BAD_FORMAT.to_string())?;
                requests.spawn(async move { archive.read_block(&block, coordinates).await });
            }
            let entries = cancellable(stop, async {
                requests
                    .join_next()
                    .await
                    .ok_or(BAD_FORMAT)?
                    .map_err(|failure| failure.to_string())?
            })
            .await?;
            tiles.extend(entries);
            progress(done, total);
        }
        tiles.sort_unstable_by_key(|tile| tile.offset);
        Ok(tiles)
    }

    async fn read_block(
        &self,
        block: &[u8; 33],
        coordinates: Vec<Coordinate>,
    ) -> Result<Vec<Tile>, String> {
        let [xmin, ymin, xmax, ymax] = [block[9], block[10], block[11], block[12]].map(u32::from);
        let tiles_offset = int(&block[13..21]);
        let tiles_length = int(&block[21..29]);
        let index_offset = tiles_offset.checked_add(tiles_length).ok_or(BAD_FORMAT)?;
        let width = xmax.checked_sub(xmin).ok_or(BAD_FORMAT)? + 1;
        let height = ymax.checked_sub(ymin).ok_or(BAD_FORMAT)? + 1;
        let index = self
            .block_index(
                index_offset,
                int(&block[29..33]),
                u64::from(width * height) * 12,
            )
            .await?;
        if index.len() != (width * height * 12) as usize {
            return Err(BAD_FORMAT.into());
        }
        let mut tiles = Vec::new();
        for (z, x, y) in coordinates {
            let (local_x, local_y) = (x % 256, y % 256);
            if !(xmin..=xmax).contains(&local_x) || !(ymin..=ymax).contains(&local_y) {
                continue;
            }
            let slot = (((local_y - ymin) * width + (local_x - xmin)) * 12) as usize;
            let relative = int(&index[slot..slot + 8]);
            let length = int(&index[slot + 8..slot + 12]);
            if length == 0 {
                continue;
            }
            if length > MAX_RANGE
                || relative
                    .checked_add(length)
                    .is_none_or(|end| end > tiles_length)
            {
                return Err(BAD_FORMAT.into());
            }
            tiles.push(Tile {
                z,
                x,
                y,
                offset: tiles_offset + relative,
                length,
            });
        }
        Ok(tiles)
    }

    async fn block_index(
        &self,
        offset: u64,
        length: u64,
        limit: u64,
    ) -> Result<Arc<Vec<u8>>, String> {
        if let Ok(cache) = INDEX_CACHE.lock() {
            if let Some(entry) = cache.iter().find(|entry| {
                entry.revision == self.revision && entry.offset == offset && entry.length == length
            }) {
                return Ok(entry.bytes.clone());
            }
        }
        let packed = self.range(offset, length).await?;
        let bytes = Arc::new(decode(&packed, 2, limit)?);
        if let Ok(mut cache) = INDEX_CACHE.lock() {
            if cache.len() == INDEX_CACHE_BLOCKS {
                cache.pop_front();
            }
            cache.push_back(CachedIndex {
                revision: self.revision.clone(),
                offset,
                length,
                bytes: bytes.clone(),
            });
        }
        Ok(bytes)
    }
}

pub fn batches(tiles: Vec<Tile>) -> Vec<Batch> {
    let mut batches: Vec<Batch> = Vec::new();
    for tile in tiles {
        let end = tile.offset + tile.length;
        if let Some((start, previous_end, members)) = batches.last_mut() {
            if tile.offset <= *previous_end + 4096 && end - *start <= MAX_RANGE {
                *previous_end = (*previous_end).max(end);
                members.push(tile);
                continue;
            }
        }
        batches.push((tile.offset, end, vec![tile]));
    }
    batches
}
