//! Temporary file uploads, as `WithFileUploads`: `wire:model` on a file input uploads the file to
//! a signed URL, and sets the property to a [`TemporaryUpload`].

use std::fmt;
use std::time::{Duration, SystemTime};

use futures_util::StreamExt as _;
use laravel::container::Inject;
use laravel::http::{Json, Request, Response, StatusCode, UploadedFile, header};
use laravel::storage::{Bytes, Disk};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::component::{DynComponent, State};
use crate::manager::{LivewireManager, LockedProperty, PropertyNotFound};
use crate::state::get_path;
use crate::wire::Wire;

const PREFIX: &str = "livewire-file:";

/// A file the browser uploaded for a component property, as `TemporaryUploadedFile`. Give a
/// component an `Option<TemporaryUpload>` property (or `Vec<TemporaryUpload>` for a `multiple`
/// input), bind a file input to it with `wire:model`, and store the upload to keep it:
///
/// ```ignore
/// #[derive(Default, Serialize, Deserialize, livewire::Properties)]
/// pub struct UploadPhoto {
///     pub photo: Option<TemporaryUpload>,
/// }
///
/// #[livewire::component]
/// impl UploadPhoto {
///     pub async fn save(&mut self) -> laravel::Result<()> {
///         if let Some(photo) = &self.photo {
///             photo.store("photos").await?;
///         }
///         Ok(())
///     }
/// }
/// ```
///
/// Only the server names uploads: the browser can't set an upload property to a file of its
/// choosing, since an update that mentions one is rejected as a tampered payload.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct TemporaryUpload {
    filename: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Meta {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    content_type: String,
    #[serde(default)]
    size: u64,
}

impl fmt::Debug for TemporaryUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TemporaryUpload").field(&self.filename).finish()
    }
}

impl Serialize for TemporaryUpload {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{PREFIX}{}", self.filename))
    }
}

impl<'de> Deserialize<'de> for TemporaryUpload {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.strip_prefix(PREFIX)
            .filter(|name| valid_filename(name))
            .map(|name| Self {
                filename: name.to_owned(),
            })
            .ok_or_else(|| serde::de::Error::custom("not a temporary upload"))
    }
}

/// Whether a filename names a file in the temporary directory, with no path in it.
fn valid_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_'))
}

/// Whether a value the browser sent names a temporary upload anywhere in it.
pub(crate) fn mentions_upload(value: &Value) -> bool {
    match value {
        Value::String(text) => text.starts_with(PREFIX),
        Value::Array(list) => list.iter().any(mentions_upload),
        Value::Object(map) => map.values().any(mentions_upload),
        _ => false,
    }
}

impl TemporaryUpload {
    /// The upload's name in the temporary directory.
    #[must_use]
    pub fn filename(&self) -> &str {
        &self.filename
    }

    async fn place() -> laravel::Result<(Disk, String)> {
        let manager = crate::manager().await?;
        let disk = manager.upload_disk()?;
        Ok((disk, manager.0.config.uploads.directory.clone()))
    }

    /// The upload's path on the temporary upload disk.
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn path(&self) -> laravel::Result<String> {
        let (_, directory) = Self::place().await?;
        Ok(format!("{directory}/{}", self.filename))
    }

    async fn meta(&self) -> laravel::Result<Meta> {
        let (disk, directory) = Self::place().await?;
        let raw = disk.get(&format!("{directory}/{}.json", self.filename)).await;
        Ok(raw
            .ok()
            .and_then(|raw| serde_json::from_slice::<Meta>(&raw).ok())
            .unwrap_or_else(|| Meta {
                name: self.filename.clone(),
                ..Meta::default()
            }))
    }

    /// The file's name on the user's computer.
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn client_name(&self) -> laravel::Result<String> {
        Ok(self.meta().await?.name)
    }

    /// The file's size in bytes.
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn size(&self) -> laravel::Result<u64> {
        Ok(self.meta().await?.size)
    }

    /// The file's MIME type, as the browser sent it.
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn mime_type(&self) -> laravel::Result<String> {
        let meta = self.meta().await?;
        Ok(if meta.content_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            meta.content_type
        })
    }

    /// The extension of the file's original name, without the dot, in lowercase.
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn extension(&self) -> laravel::Result<String> {
        Ok(extension_of(&self.meta().await?))
    }

    /// The file's contents.
    ///
    /// # Errors
    ///
    /// Fails when the file is gone, such as after the cleanup a day later.
    pub async fn get(&self) -> laravel::Result<Bytes> {
        let (disk, directory) = Self::place().await?;
        disk.get(&format!("{directory}/{}", self.filename)).await
    }

    /// Stores the upload in `directory` on the default disk under a random name with the file's
    /// extension, and returns its path there.
    ///
    /// # Errors
    ///
    /// Fails when the file can't be read or written.
    pub async fn store(&self, directory: &str) -> laravel::Result<String> {
        let name = format!("{}.{}", laravel::str::random(40), self.extension().await?);
        self.store_as(directory, &name).await
    }

    /// Stores the upload in `directory` on the default disk as `name`, and returns its path.
    ///
    /// # Errors
    ///
    /// Fails when the file can't be read or written.
    pub async fn store_as(&self, directory: &str, name: &str) -> laravel::Result<String> {
        self.store_on(&laravel::storage::default_disk()?, directory, name).await
    }

    /// Stores the upload in `directory` on `disk` as `name`, and returns its path there.
    ///
    /// # Errors
    ///
    /// Fails when the file can't be read or written.
    pub async fn store_on(&self, disk: &Disk, directory: &str, name: &str) -> laravel::Result<String> {
        let directory = directory.trim_matches('/');
        let destination = if directory.is_empty() {
            name.to_owned()
        } else {
            format!("{directory}/{name}")
        };
        let contents = self.get().await?;
        disk.put(&destination, contents).await?;
        Ok(destination)
    }

    /// Deletes the temporary file.
    ///
    /// # Errors
    ///
    /// Fails when the file can't be deleted.
    pub async fn delete(&self) -> laravel::Result<()> {
        let (disk, directory) = Self::place().await?;
        disk.delete(&format!("{directory}/{}", self.filename)).await?;
        disk.delete(&format!("{directory}/{}.json", self.filename)).await?;
        Ok(())
    }

    /// Whether the upload's type may be shown through [`temporary_url`](Self::temporary_url).
    ///
    /// # Errors
    ///
    /// Fails when the application didn't register the Livewire provider.
    pub async fn is_previewable(&self) -> laravel::Result<bool> {
        let manager = crate::manager().await?;
        let extension = self.extension().await?;
        Ok(manager.0.config.uploads.preview_mimes.contains(&extension))
    }

    /// A signed URL that shows the upload, such as an image preview, for thirty minutes.
    ///
    /// # Errors
    ///
    /// Fails when the upload's type isn't previewable.
    pub async fn temporary_url(&self) -> laravel::Result<String> {
        if !self.is_previewable().await? {
            return Err(laravel::Error::msg(format!(
                "livewire: file with extension [{}] is not previewable",
                self.extension().await?
            )));
        }
        laravel::url::temporary_signed_route(preview_file, Duration::from_secs(30 * 60), self.filename.as_str())
    }
}

fn extension_of(meta: &Meta) -> String {
    let from_name = meta
        .name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .filter(|extension| !extension.is_empty() && extension.len() <= 10);
    from_name.unwrap_or_else(|| {
        match meta.content_type.as_str() {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/svg+xml" => "svg",
            "application/pdf" => "pdf",
            "text/plain" => "txt",
            "text/csv" => "csv",
            _ => "bin",
        }
        .to_owned()
    })
}

impl LivewireManager {
    /// The disk temporary uploads live on.
    pub(crate) fn upload_disk(&self) -> laravel::Result<Disk> {
        match &self.0.config.uploads.disk {
            Some(name) => laravel::storage::disk(name),
            None => laravel::storage::default_disk(),
        }
    }

    /// Signs a temporary upload's name, so the browser can refer to it without being able to
    /// name someone else's, as `TemporaryUploadedFile::signPath` does.
    pub(crate) fn sign_upload(&self, name: &str) -> String {
        format!("{}:{name}", self.0.signer.mac(&[b"livewire-upload:", name.as_bytes()]))
    }

    /// The name in a signed upload reference, when its signature holds.
    pub(crate) fn verify_upload(&self, signed: &str) -> Option<String> {
        let (signature, name) = signed.split_once(':')?;
        (valid_filename(name) && self.0.signer.verify(&[b"livewire-upload:", name.as_bytes()], signature))
            .then(|| name.to_owned())
    }

    /// Runs a step of an upload the browser drives, as `WithFileUploads` does.
    pub(crate) async fn upload_action(
        &self,
        component: &mut Box<dyn DynComponent>,
        wire: &mut Wire,
        request: &Request,
        method: &str,
        params: &[Value],
    ) -> laravel::Result<Value> {
        let name = params.first().and_then(Value::as_str).unwrap_or_default().to_owned();
        let property = name.split('.').next().unwrap_or_default().to_owned();
        let state: State = component.state()?;
        if !state.contains_key(&property) {
            return Err(PropertyNotFound {
                property,
                component: wire.name.clone(),
            }
            .into());
        }
        if component.locked().contains(&property) {
            return Err(LockedProperty { property }.into());
        }
        let flag = |index: usize, default: bool| params.get(index).and_then(Value::as_bool).unwrap_or(default);

        match method {
            "_startUpload" => {
                let url = laravel::url::temporary_signed_route(upload_file, self.0.config.uploads.max_upload_time, ())?;
                wire.dispatch("upload:generatedSignedUrl", json!({ "name": name, "url": url }))
                    .self_only();
                Ok(Value::Null)
            }
            "_finishUpload" => {
                let signed: Vec<String> = params
                    .get(1)
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .unwrap_or_default();
                let multiple = flag(2, false);
                let append = flag(3, true);
                if self.0.config.uploads.cleanup {
                    self.cleanup_old_uploads().await;
                }
                let mut files = Vec::with_capacity(signed.len());
                for reference in &signed {
                    let Some(filename) = self.verify_upload(reference) else {
                        return Err(laravel::abort_with(StatusCode::FORBIDDEN, "Invalid upload reference."));
                    };
                    files.push(filename);
                }
                if files.is_empty() {
                    return Err(laravel::Error::msg("livewire: _finishUpload received no files"));
                }
                wire.dispatch("upload:finished", json!({ "name": name, "tmpFilenames": files }))
                    .self_only();

                let segments: Vec<String> = name.split('.').map(str::to_owned).collect();
                let refs: Vec<&str> = name.split('.').collect();
                let current = get_path(&Value::Object(state), &refs).cloned().unwrap_or(Value::Null);
                let mut values: Vec<Value> = files.iter().map(|file| json!(format!("{PREFIX}{file}"))).collect();
                let value = if multiple || current.is_array() {
                    if append && let Value::Array(existing) = current {
                        let mut combined = existing;
                        combined.append(&mut values);
                        values = combined;
                    }
                    Value::Array(values)
                } else {
                    values.remove(0)
                };
                self.update_property(component, wire, request, &segments, value).await?;
                self.finish_update(component, wire, request, &segments).await?;
                Ok(Value::Null)
            }
            "_uploadErrored" => {
                let multiple = flag(2, false);
                wire.dispatch("upload:errored", json!({ "name": name })).self_only();
                if let Some(raw) = params.get(1).and_then(Value::as_str).filter(|raw| !raw.is_empty()) {
                    let replaced = if multiple {
                        raw.replace("files", &name)
                    } else {
                        raw.replace("files.0", &name)
                    };
                    if let Ok(body) = serde_json::from_str::<Value>(&replaced)
                        && let Some(Value::Object(errors)) = body.get("errors")
                        && !errors.is_empty()
                    {
                        let mut fields: Vec<&String> = errors.keys().collect();
                        fields.sort();
                        for field in fields {
                            for message in errors[field].as_array().into_iter().flatten().filter_map(Value::as_str) {
                                wire.add_error(field.clone(), message);
                            }
                        }
                        return Err(wire.errors.clone().into());
                    }
                }
                wire.add_error(name.clone(), format!("The {name} failed to upload."));
                Err(wire.errors.clone().into())
            }
            "_removeUpload" => {
                let filename = params.get(1).and_then(Value::as_str).unwrap_or_default().to_owned();
                let reference = json!(format!("{PREFIX}{filename}"));
                let segments: Vec<String> = name.split('.').map(str::to_owned).collect();
                let refs: Vec<&str> = name.split('.').collect();
                let current = get_path(&Value::Object(state), &refs).cloned().unwrap_or(Value::Null);
                let value = match current {
                    Value::Array(list) => Value::Array(list.into_iter().filter(|item| *item != reference).collect()),
                    single if single == reference => Value::Null,
                    _ => return Ok(Value::Null),
                };
                if valid_filename(&filename) {
                    let upload = TemporaryUpload {
                        filename: filename.clone(),
                    };
                    let _ = upload.delete().await;
                }
                wire.dispatch("upload:removed", json!({ "name": name, "tmpFilename": filename }))
                    .self_only();
                self.update_property(component, wire, request, &segments, value).await?;
                self.finish_update(component, wire, request, &segments).await?;
                Ok(Value::Null)
            }
            _ => Ok(Value::Null),
        }
    }

    /// Deletes temporary uploads older than a day.
    async fn cleanup_old_uploads(&self) {
        let Ok(disk) = self.upload_disk() else { return };
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(24 * 60 * 60))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut files = disk.files(&self.0.config.uploads.directory);
        while let Some(Ok(file)) = files.next().await {
            if let Ok(Some(modified)) = disk.last_modified(&file).await
                && modified < cutoff
            {
                let _ = disk.delete(&file).await;
            }
        }
    }
}

#[laravel::input]
#[validate(anyone)]
struct UploadInput {
    files: Vec<UploadedFile>,
}

/// `POST {prefix}/upload-file`: stores files the browser uploads to a signed URL in the
/// temporary directory, as `FileUploadController` does.
pub async fn upload_file(manager: Inject<LivewireManager>, mut request: Request) -> laravel::Result<Response> {
    if !request.has_valid_signature() {
        return Err(laravel::abort(StatusCode::UNAUTHORIZED));
    }
    request.load_input().await?;
    let input: UploadInput = request.validate().await?;

    let max = manager.0.config.uploads.max_size;
    let mut failures = Map::new();
    if input.files.is_empty() {
        failures.insert("files".into(), json!(["The files field is required."]));
    }
    for (index, file) in input.files.iter().enumerate() {
        if max > 0 && file.size() > max * 1024 {
            failures.insert(
                format!("files.{index}"),
                json!([format!(
                    "The files.{index} field must not be greater than {max} kilobytes."
                )]),
            );
        }
    }
    if let Some(first) = failures.values().next() {
        let message = first[0].clone();
        return Ok(Response::new(Json(json!({ "message": message, "errors": failures })))
            .with_status(StatusCode::UNPROCESSABLE_ENTITY));
    }

    let disk = manager.upload_disk()?;
    let directory = &manager.0.config.uploads.directory;
    let mut paths = Vec::with_capacity(input.files.len());
    for file in &input.files {
        let filename = format!("{}.bin", laravel::str::random(40));
        let contents = file.bytes().await?;
        disk.put(&format!("{directory}/{filename}"), contents).await?;
        let meta = Meta {
            name: file.client_name().to_owned(),
            content_type: file
                .client_content_type()
                .or_else(|| file.content_type())
                .unwrap_or_default()
                .to_owned(),
            size: file.size(),
        };
        disk.put(&format!("{directory}/{filename}.json"), serde_json::to_vec(&meta)?)
            .await?;
        paths.push(manager.sign_upload(&filename));
    }

    Ok(Response::new(Json(json!({ "paths": paths }))))
}

/// `GET {prefix}/preview-file/{filename}`: shows a temporary upload through a signed URL, as
/// `FilePreviewController` does.
pub async fn preview_file(manager: Inject<LivewireManager>, request: Request) -> laravel::Result<Response> {
    if !request.has_valid_signature() {
        return Err(laravel::abort(StatusCode::UNAUTHORIZED));
    }
    let filename = request.route("filename").unwrap_or_default().to_owned();
    if !valid_filename(&filename) {
        return Err(laravel::abort(StatusCode::NOT_FOUND));
    }
    let upload = TemporaryUpload { filename };
    if !upload.is_previewable().await? {
        return Err(laravel::abort(StatusCode::NOT_FOUND));
    }
    let disk = manager.upload_disk()?;
    let path = upload.path().await?;
    if disk.missing(&path).await? {
        return Err(laravel::abort(StatusCode::NOT_FOUND));
    }
    let contents = disk.get(&path).await?;
    Ok(Response::new(contents.to_vec())
        .with_header(header::CONTENT_TYPE, upload.mime_type().await?)
        .with_header(header::CACHE_CONTROL, "private, max-age=1800"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_serialize_as_references_the_browser_cant_forge() {
        let upload = TemporaryUpload {
            filename: "abc.bin".into(),
        };
        let value = serde_json::to_value(&upload).unwrap();
        assert_eq!(value, json!("livewire-file:abc.bin"));
        assert_eq!(
            serde_json::from_value::<TemporaryUpload>(value.clone()).unwrap(),
            upload
        );
        assert!(serde_json::from_value::<TemporaryUpload>(json!("livewire-file:../etc")).is_err());
        assert!(mentions_upload(&json!({ "a": ["x", value] })));
        assert!(!mentions_upload(&json!("photo.png")));
    }
}
