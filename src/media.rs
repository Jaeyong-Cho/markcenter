//! The images of a Document, and what its links open.

use std::collections::HashSet;
use std::mem;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::{fs, io};

use data_url::DataUrl;
use gpui_kit::http_client::http::HeaderValue;
use gpui_kit::http_client::{AsyncBody, HttpClient, Request, Response, Url};
use gpui_kit::*;
use markcenter::language::tr;
use markcenter::target::Target;
use smol::io::AsyncReadExt as _;
use smol::process::Command;

use crate::open::notify;

/// The most that GPUI takes for an image.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Opens the `target` of a link, which is no Document, in its own app.
pub fn open_target(vault: &Path, target: Target, window: &mut Window, cx: &mut App) {
    let opened = match target {
        Target::Web(url) => {
            cx.open_url(&url);
            Ok(())
        }
        Target::InVault(path) => {
            let file = vault.join(path);
            // The system reports no failure.
            fs::metadata(&file).map(|_| cx.open_with_system(&file))
        }
        Target::OutOfReach => Err(out_of_reach()),
    };
    if let Err(error) = opened {
        not_opened(&error, window, cx);
    }
}

pub fn not_opened(error: &io::Error, window: &mut Window, cx: &mut App) {
    let title = tr("The link was not opened.", "링크를 열지 못했습니다.");
    notify(title, error, window, cx);
}

fn out_of_reach() -> io::Error {
    io::Error::other(tr(
        "It leads neither into this vault nor to the web.",
        "이 Vault 안이나 웹으로 가는 주소가 아닙니다.",
    ))
}

/// The image at the `url` written in `document`.
pub fn image(vault: &Path, document: &str, url: &SharedUri) -> ImageSource {
    if url.starts_with("data:") {
        let url = url.clone();
        return ImageSource::from(move |window: &mut Window, cx: &mut App| {
            window.use_asset::<Embedded>(&url, cx)
        });
    }
    let image: Resource = match Target::of(document, url) {
        Target::Web(url) => SharedUri::from(url).into(),
        Target::InVault(path) => vault.join(path).into(),
        Target::OutOfReach => {
            return ImageSource::from(|_: &mut Window, _: &mut App| {
                Some(Err(out_of_reach().into()))
            });
        }
    };
    ImageSource::from(move |window: &mut Window, cx: &mut App| {
        let loaded = window.use_asset::<ImgResourceLoader>(&image, cx)?;
        if loaded.is_err() || matches!(image, Resource::Path(_)) {
            cx.default_global::<Stale>().0.insert(image.clone());
        }
        Some(loaded)
    })
}

/// The images to load again for the next Document: files, which may change, and those that failed.
#[derive(Default)]
struct Stale(HashSet<Resource>);

impl Global for Stale {}

/// Has images that may have changed load again when they are next drawn.
pub fn refresh_images(cx: &mut App) {
    let images = mem::take(&mut cx.default_global::<Stale>().0);
    load_again(images, cx);
}

/// Has the images in the `files` load again when they are next drawn.
pub fn refresh_files(files: &HashSet<PathBuf>, cx: &mut App) {
    let stale = &mut cx.default_global::<Stale>().0;
    let changed =
        |image: &Resource| matches!(image, Resource::Path(file) if files.contains(&**file));
    let images = stale.extract_if(changed).collect();
    load_again(images, cx);
}

fn load_again(images: HashSet<Resource>, cx: &mut App) {
    for image in images {
        if let Some(Ok(loaded)) = cx.fetch_asset::<ImgResourceLoader>(&image) {
            cx.drop_image(loaded, None);
        }
        cx.remove_asset::<ImgResourceLoader>(&image);
    }
}

/// Loads an image that its address holds.
enum Embedded {}

impl Asset for Embedded {
    type Source = SharedUri;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(url: SharedUri, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let invalid = || io::Error::from(io::ErrorKind::InvalidData);
            let url = DataUrl::process(&url).map_err(|_| invalid())?;
            let format =
                ImageFormat::from_mime_type(&url.mime_type().to_string()).ok_or_else(invalid)?;
            let (bytes, _) = url.decode_to_vec().map_err(|_| invalid())?;
            Ok(Image::from_bytes(format, bytes).to_image_data(renderer)?)
        }
    }
}

/// Fetches what GPUI asks for, which is images from the web, with the `curl` of the system. macOS
/// and Windows come with one.
pub struct Curl;

impl HttpClient for Curl {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> smol::future::Boxed<Result<Response<AsyncBody>>> {
        Box::pin(async move {
            let mut curl = Command::new("curl");
            // First: leaves out the user's own settings.
            curl.arg("--disable")
                .args(["--silent", "--fail", "--location", "--globoff"])
                .args(["--proto", "=http,https", "--proto-redir", "=http,https"])
                .args(["--max-redirs", "10", "--max-time", "60"])
                .arg("--url")
                .arg(request.uri().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            #[cfg(windows)]
            {
                use smol::process::windows::CommandExt as _;
                // CREATE_NO_WINDOW: no console flashes up.
                curl.creation_flags(0x0800_0000);
            }
            let mut curl = curl.spawn()?;
            let mut body = Vec::new();
            if let Some(output) = curl.stdout.take() {
                // One byte more, which GPUI refuses.
                output.take(MAX_BYTES + 1).read_to_end(&mut body).await?;
            }
            // A longer one keeps curl waiting, so it is stopped instead.
            if body.len() as u64 <= MAX_BYTES && !curl.status().await?.success() {
                return Err(io::Error::other("curl could not fetch it").into());
            }
            Ok(Response::new(body.into()))
        })
    }
}
