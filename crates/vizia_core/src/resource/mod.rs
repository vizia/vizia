//! Resource management for fonts, themes, images, and translations.

mod file_resource_loader;
mod image_id;
mod url_resource_loader;

pub use file_resource_loader::FileResourceLoader;
pub use image_id::ImageId;
#[cfg(feature = "url-loader")]
pub use url_resource_loader::UrlResourceLoader;
use vizia_id::IdManager;
use vizia_reactive::{Scope, Signal, SignalGet, SignalUpdate};

use crate::context::ResourceContext;
use crate::entity::Entity;
use crate::prelude::IntoCssStr;
// use crate::view::Canvas;
use fluent_bundle::types::FluentNumber;
use fluent_bundle::{FluentArgs, FluentBundle, FluentResource, FluentValue};
use hashbrown::{HashMap, HashSet};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::fmt;
use unic_langid::LanguageIdentifier;

/// Error type for translation operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationError {
    /// FTL file syntax is invalid.
    InvalidFtl(String),
    /// Failed to add resource to translation bundle.
    BundleError(String),
}

impl fmt::Display for TranslationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TranslationError::InvalidFtl(msg) => write!(f, "Invalid FTL syntax: {}", msg),
            TranslationError::BundleError(msg) => {
                write!(f, "Failed to add to translation bundle: {}", msg)
            }
        }
    }
}

impl std::error::Error for TranslationError {}

fn fluent_number<'a>(positional: &[FluentValue<'a>], named: &FluentArgs) -> FluentValue<'a> {
    let Some(first) = positional.first() else {
        return FluentValue::Error;
    };

    let mut number = match first {
        FluentValue::Number(num) => num.clone(),
        FluentValue::String(value) => match value.parse::<FluentNumber>() {
            Ok(number) => number,
            Err(_) => return FluentValue::Error,
        },
        _ => return FluentValue::Error,
    };

    number.options.merge(named);
    FluentValue::Number(number)
}

fn style_str(args: &FluentArgs, key: &str) -> Option<String> {
    match args.get(key) {
        Some(FluentValue::String(value)) => Some(value.to_string()),
        _ => None,
    }
}

fn datetime_format_pattern(args: &FluentArgs) -> String {
    let weekday = match style_str(args, "weekday").as_deref() {
        Some("long") => Some("%A"),
        Some("short") => Some("%a"),
        _ => None,
    };

    let month = match style_str(args, "month").as_deref() {
        Some("long") => Some("%B"),
        Some("short") => Some("%b"),
        Some("2-digit") => Some("%m"),
        Some("numeric") => Some("%-m"),
        _ => None,
    };

    let day = match style_str(args, "day").as_deref() {
        Some("2-digit") => Some("%d"),
        Some("numeric") => Some("%-d"),
        _ => None,
    };

    let year = match style_str(args, "year").as_deref() {
        Some("2-digit") => Some("%y"),
        Some("numeric") => Some("%Y"),
        _ => None,
    };

    let hour = match style_str(args, "hour").as_deref() {
        Some("2-digit") => Some("%H"),
        Some("numeric") => Some("%-H"),
        _ => None,
    };

    let minute = match style_str(args, "minute").as_deref() {
        Some("2-digit") => Some("%M"),
        Some("numeric") => Some("%-M"),
        _ => None,
    };

    let mut date_parts = Vec::new();
    if let Some(part) = weekday {
        date_parts.push(part);
    }
    if let Some(part) = month {
        date_parts.push(part);
    }
    if let Some(part) = day {
        date_parts.push(part);
    }
    if let Some(part) = year {
        date_parts.push(part);
    }

    let mut pattern = date_parts.join(" ");
    if hour.is_some() || minute.is_some() {
        if !pattern.is_empty() {
            pattern.push(' ');
        }
        let mut time_parts = Vec::new();
        if let Some(part) = hour {
            time_parts.push(part);
        }
        if let Some(part) = minute {
            time_parts.push(part);
        }
        pattern.push_str(&time_parts.join(":"));
    }

    if pattern.is_empty() { "%Y-%m-%d %H:%M:%S".to_string() } else { pattern }
}

fn fluent_datetime<'a>(positional: &[FluentValue<'a>], named: &FluentArgs) -> FluentValue<'a> {
    let Some(first) = positional.first() else {
        return FluentValue::Error;
    };

    let millis = match first {
        FluentValue::Number(num) => num.value,
        FluentValue::String(value) => match value.parse::<f64>() {
            Ok(millis) => millis,
            Err(_) => return FluentValue::Error,
        },
        _ => return FluentValue::Error,
    };

    // NaN would cast to 0 and render the epoch; infinities saturate and are rejected below anyway.
    if !millis.is_finite() {
        return FluentValue::Error;
    }

    // Round toward negative infinity, like `timestamp_millis` in `localization`.
    let Ok(timestamp) = Timestamp::from_millisecond(millis.floor() as i64) else {
        return FluentValue::Error;
    };

    let pattern = datetime_format_pattern(named);
    match jiff::fmt::strtime::format(&pattern, &timestamp.to_zoned_datetime(TimeZone::UTC)) {
        Ok(text) => FluentValue::String(text.into()),
        Err(_) => FluentValue::Error,
    }
}

fn make_bundle(lang: LanguageIdentifier) -> FluentBundle<FluentResource> {
    let mut bundle = FluentBundle::new(vec![lang]);

    bundle.add_function("NUMBER", fluent_number).expect("Failed to register NUMBER function");
    bundle.add_function("DATETIME", fluent_datetime).expect("Failed to register DATETIME function");

    bundle
}

/// Structured diagnostics emitted by localization while resolving messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LocalizationIssue {
    /// A message key was not found in any fallback bundle.
    MissingMessage { key: String, requested_locale: String },
    /// A message attribute was not found in any fallback bundle.
    MissingAttribute { key: String, attribute: String, requested_locale: String },
    /// Fluent formatting reported errors while resolving a message.
    FormatError { key: String, locale: String, details: String },
}

impl fmt::Display for LocalizationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocalizationIssue::MissingMessage { key, requested_locale } => {
                write!(f, "Missing localized message '{}' for locale '{}'.", key, requested_locale)
            }
            LocalizationIssue::MissingAttribute { key, attribute, requested_locale } => write!(
                f,
                "Missing localized attribute '{}.{}' for locale '{}'.",
                key, attribute, requested_locale
            ),
            LocalizationIssue::FormatError { key, locale, details } => {
                write!(f, "Formatting error for key '{}' in locale '{}': {}", key, locale, details)
            }
        }
    }
}

/// Request to load an image resource.
#[derive(Debug, Clone)]
pub struct ImageRequest {
    /// Name used to reference the loaded image in styles and image views.
    pub name: String,
    /// Path or URL to the image resource.
    pub path: String,
    /// How long the image should be retained in memory.
    pub policy: ImageRetentionPolicy,
}

/// Request to load a font resource.
#[derive(Debug, Clone)]
pub struct FontRequest {
    /// Path or URL to the font resource.
    pub path: String,
}

/// Request to load a translation resource.
#[derive(Debug, Clone)]
pub struct TranslationRequest {
    /// Language identifier this translation file belongs to.
    pub lang: LanguageIdentifier,
    /// Path or URL to the translation resource.
    pub path: String,
}

/// Loading status of a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadingStatus {
    /// Resource has not been loaded yet.
    NotLoaded,
    /// Resource is currently loading.
    Loading,
    /// Resource has been successfully loaded.
    Loaded,
    /// Resource failed to load.
    Error,
}

/// Preferred execution strategy for handling a single resource request.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ResourceLoadExecution {
    /// Let loaders choose their default strategy.
    #[default]
    Auto,
    /// Prefer asynchronous loading.
    Async,
    /// Prefer synchronous loading.
    Sync,
}

/// Per-request options that influence how a resource is loaded.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ResourceLoadOptions {
    /// Preferred execution strategy for this request.
    pub execution: ResourceLoadExecution,
}

impl ResourceLoadOptions {
    /// Construct options with automatic execution strategy selection.
    pub const fn auto() -> Self {
        Self { execution: ResourceLoadExecution::Auto }
    }

    /// Construct options that prefer asynchronous loading.
    pub const fn asynchronous() -> Self {
        Self { execution: ResourceLoadExecution::Async }
    }

    /// Construct options that prefer synchronous loading.
    pub const fn synchronous() -> Self {
        Self { execution: ResourceLoadExecution::Sync }
    }
}

/// A resource request that loaders can handle.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum ResourceRequest {
    /// Request to load an image.
    Image(ImageRequest),
    /// Request to load a font.
    Font(FontRequest),
    /// Request to load a translation file.
    Translation(TranslationRequest),
}

impl ResourceRequest {
    /// Returns the canonical resource path associated with this request.
    pub fn path(&self) -> &str {
        match self {
            ResourceRequest::Image(req) => &req.path,
            ResourceRequest::Font(req) => &req.path,
            ResourceRequest::Translation(req) => &req.path,
        }
    }
}

/// A resource request queued for dispatch, paired with loader policy.
#[derive(Debug, Clone)]
pub struct QueuedResourceRequest {
    /// Request payload describing what to load.
    pub request: ResourceRequest,
    /// Loader policy describing how to perform the load.
    pub options: ResourceLoadOptions,
}

/// Trait for loading resources asynchronously or from various sources.
///
/// Loaders are invoked in chain-of-responsibility order when a resource is requested.
/// Return `true` to indicate the request was handled (no further loaders are tried),
/// or `false` to continue to the next loader.
pub trait ResourceLoader: Send + Sync + 'static {
    /// Attempt to load a resource.
    ///
    /// `request` describes what to load, while `options` describes how to load it.
    /// Return `true` if this loader handled the request, `false` to try the next loader.
    fn load(
        &self,
        request: ResourceRequest,
        options: ResourceLoadOptions,
        cx: &mut ResourceContext,
    ) -> bool;

    /// Query the loading status of a resource path.
    ///
    /// Default implementation returns `NotLoaded` — override to track async loading progress.
    fn status(&self, _path: &str) -> LoadingStatus {
        LoadingStatus::NotLoaded
    }
}

pub(crate) enum ImageOrSvg {
    Svg(skia_safe::svg::Dom),
    Image(skia_safe::Image),
}

pub(crate) struct StoredImage {
    pub image: ImageOrSvg,
    pub retention_policy: ImageRetentionPolicy,
    pub used: bool,
    pub dirty: bool,
    pub observers: HashSet<Entity>,
}

/// An image should be stored in the resource manager.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum ImageRetentionPolicy {
    ///  The image should live for the entire duration of the application.
    Forever,
    /// The image should be dropped when not used for one frame.
    DropWhenUnusedForOneFrame,
    /// The image should be dropped when no views are using the image.
    DropWhenNoObservers,
}

#[doc(hidden)]
#[derive(Default)]
pub struct ResourceManager {
    pub styles: Vec<Box<dyn IntoCssStr>>,

    pub(crate) image_id_manager: IdManager<ImageId>,
    pub(crate) images: HashMap<ImageId, StoredImage>,
    pub(crate) image_ids: HashMap<String, ImageId>,
    pub(crate) image_sources: HashMap<String, String>,

    pub translations: HashMap<LanguageIdentifier, FluentBundle<FluentResource>>,

    pub language: LanguageIdentifier,

    pub(crate) resource_loaders: Vec<Box<dyn ResourceLoader>>,
    /// Resource requests waiting to be dispatched through the configured loader chain.
    pub(crate) pending_requests: Vec<QueuedResourceRequest>,
    /// Reactive status tracking per resource path.
    /// Signals allow automatic updates to Memos when status changes.
    pub(crate) loading_status: HashMap<String, Signal<LoadingStatus>>,
    /// Owns the status signals. They are cached here across view rebuilds, so they must not be
    /// created in the scope of whichever binding, list item or window first requested them.
    status_scope: Scope,
}

impl ResourceManager {
    pub fn new() -> Self {
        // Get the system locale
        let locale = sys_locale::get_locale().and_then(|l| l.parse().ok()).unwrap_or_default();

        let mut image_id_manager = IdManager::new();

        // Create root id for broken image
        image_id_manager.create();

        let images = HashMap::new();

        #[cfg(feature = "url-loader")]
        // Keep file loading ahead of URL loading so local/file:// paths are resolved first.
        let resource_loaders: Vec<Box<dyn ResourceLoader>> =
            vec![Box::new(FileResourceLoader), Box::new(UrlResourceLoader::default())];

        #[cfg(not(feature = "url-loader"))]
        let resource_loaders: Vec<Box<dyn ResourceLoader>> = vec![Box::new(FileResourceLoader)];

        ResourceManager {
            image_id_manager,
            images,
            image_ids: HashMap::new(),
            image_sources: HashMap::new(),
            styles: Vec::new(),

            translations: HashMap::from([(
                LanguageIdentifier::default(),
                make_bundle(LanguageIdentifier::default()),
            )]),

            language: locale,
            resource_loaders,
            pending_requests: Vec::new(),
            loading_status: HashMap::new(),
            status_scope: Scope::current().create_child(),
        }
    }

    /// Registers a stable image key to source path/URL mapping.
    pub(crate) fn register_image_source(&mut self, name: String, path: String) {
        self.image_sources.insert(name, path);
    }

    /// Resolves an image key to its source path/URL when registered.
    pub(crate) fn resolve_image_source<'a>(&'a self, name_or_path: &'a str) -> &'a str {
        self.image_sources.get(name_or_path).map(String::as_str).unwrap_or(name_or_path)
    }

    pub(crate) fn report_localization_issue(&self, issue: LocalizationIssue) {
        // Localization issues are non-fatal and intended for diagnostics.
        log::warn!("{}", issue);
    }

    pub fn renegotiate_language(&mut self) {
        let available_native = self
            .translations
            .keys()
            .filter(|&x| x != &LanguageIdentifier::default())
            .collect::<Vec<_>>();
        let locale_native = sys_locale::get_locale()
            .and_then(|l| l.parse().ok())
            .unwrap_or_else(|| available_native.first().copied().cloned().unwrap_or_default());
        let available = available_native
            .iter()
            .map(|locale| locale.to_string().parse::<fluent_langneg::LanguageIdentifier>())
            .collect::<Result<Vec<_>, _>>()
            .expect("unic-langid identifiers must parse as ICU locale identifiers");
        let locale = locale_native
            .to_string()
            .parse::<fluent_langneg::LanguageIdentifier>()
            .expect("unic-langid identifiers must parse as ICU locale identifiers");
        let default = LanguageIdentifier::default()
            .to_string()
            .parse::<fluent_langneg::LanguageIdentifier>()
            .expect("default locale must parse as an ICU locale identifier");
        let langs = fluent_langneg::negotiate::negotiate_languages(
            &[locale],
            &available,
            Some(&default),
            fluent_langneg::NegotiationStrategy::Filtering,
        );
        self.language = langs
            .first()
            .expect("language negotiation must return its default locale")
            .to_string()
            .parse()
            .expect("negotiated ICU locale must parse as a unic-langid identifier");
    }

    fn negotiate_translation_locale(&self, locale: &LanguageIdentifier) -> LanguageIdentifier {
        if locale != &LanguageIdentifier::default() && self.translations.contains_key(locale) {
            return locale.clone();
        }

        let available = self
            .translations
            .keys()
            .filter(|&lang| lang != &LanguageIdentifier::default())
            .collect::<Vec<_>>();

        if available.is_empty() {
            return LanguageIdentifier::default();
        }

        // Pick a fallback from the registered translations: prefer `self.language` if it
        // is one of them, otherwise the first registered translation. `available` is
        // non-empty here (checked above), so `available.first()` is always `Some`.
        let first_available = *available.first().expect("non-empty checked above");
        let fallback_native =
            if available.contains(&&self.language) { &self.language } else { first_available };
        let available_icu = available
            .iter()
            .map(|locale| locale.to_string().parse::<fluent_langneg::LanguageIdentifier>())
            .collect::<Result<Vec<_>, _>>()
            .expect("unic-langid identifiers must parse as ICU locale identifiers");
        let locale_icu = locale
            .to_string()
            .parse::<fluent_langneg::LanguageIdentifier>()
            .expect("unic-langid identifier must parse as an ICU locale identifier");
        let fallback_icu = fallback_native
            .to_string()
            .parse::<fluent_langneg::LanguageIdentifier>()
            .expect("unic-langid identifier must parse as an ICU locale identifier");
        let langs = fluent_langneg::negotiate::negotiate_languages(
            &[locale_icu],
            &available_icu,
            Some(&fallback_icu),
            fluent_langneg::NegotiationStrategy::Filtering,
        );

        let negotiated = langs.first().map(|lang| {
            lang.to_string()
                .parse()
                .expect("negotiated ICU locale must parse as a unic-langid identifier")
        });

        negotiated
            .filter(|locale| available.contains(&locale))
            .unwrap_or_else(|| fallback_native.clone())
    }

    pub fn translation_locales(&self, locale: &LanguageIdentifier) -> Vec<LanguageIdentifier> {
        let mut locales = Vec::new();

        if self.translations.contains_key(locale) {
            locales.push(locale.clone());
        }

        let negotiated = self.negotiate_translation_locale(locale);
        if !locales.contains(&negotiated) {
            locales.push(negotiated);
        }

        let default = LanguageIdentifier::default();
        if !locales.contains(&default) {
            locales.push(default);
        }

        locales
    }

    pub fn add_translation(
        &mut self,
        lang: LanguageIdentifier,
        ftl: String,
    ) -> Result<(), TranslationError> {
        match fluent_bundle::FluentResource::try_new(ftl) {
            Ok(res) => {
                let bundle =
                    self.translations.entry(lang.clone()).or_insert_with(|| make_bundle(lang));
                bundle.add_resource(res).map_err(|errors| {
                    let msg = format!("{:?}", errors);
                    TranslationError::BundleError(msg)
                })?;
                self.renegotiate_language();
                Ok(())
            }
            Err((_, parse_errors)) => {
                let msg =
                    parse_errors.iter().map(|e| format!("{:?}", e)).collect::<Vec<_>>().join("; ");
                Err(TranslationError::InvalidFtl(msg))
            }
        }
    }

    pub fn current_translation(
        &self,
        locale: &LanguageIdentifier,
    ) -> &FluentBundle<FluentResource> {
        let locale = self.translation_locales(locale).into_iter().next().unwrap();
        self.translations.get(&locale).unwrap()
    }

    pub fn mark_images_unused(&mut self) {
        for (_, img) in self.images.iter_mut() {
            img.used = false;
        }
    }

    pub fn evict_unused_images(&mut self) {
        let rem = self
            .images
            .iter()
            .filter_map(|(id, img)| match img.retention_policy {
                ImageRetentionPolicy::DropWhenUnusedForOneFrame => (!img.used).then_some(*id),

                ImageRetentionPolicy::DropWhenNoObservers => {
                    img.observers.is_empty().then_some(*id)
                }

                ImageRetentionPolicy::Forever => None,
            })
            .collect::<Vec<_>>();

        for id in rem {
            self.images.remove(&id);

            // Collect all name→id mappings that point to this id.
            let removed_names = self
                .image_ids
                .iter()
                .filter_map(|(name, img_id)| (*img_id == id).then_some(name.clone()))
                .collect::<Vec<_>>();

            // Remove each name from image_ids and image_sources, recording the resolved
            // source paths (image_sources maps name→path; for direct-path references the
            // name IS the path, so fall back to the name itself).
            let mut source_paths = Vec::new();
            for name in removed_names {
                self.image_ids.remove(&name);
                let source_path = self.image_sources.remove(&name).unwrap_or(name);
                source_paths.push(source_path);
            }

            // Clear loading_status for each source path, but only when no remaining
            // image_sources entry still references it (another name may alias the same path).
            for source_path in source_paths {
                if !self.image_sources.values().any(|p| p == &source_path) {
                    self.loading_status.remove(&source_path);
                }
            }

            self.image_id_manager.destroy(id);
        }
    }

    /// Query the loading status of a resource path.
    pub fn resource_status(&self, path: &str) -> LoadingStatus {
        // First check cached status signal
        if let Some(signal) = self.loading_status.get(path) {
            return signal.get();
        }

        // If not in cache, ask each loader in the chain
        for loader in &self.resource_loaders {
            let status = loader.status(path);
            if status != LoadingStatus::NotLoaded {
                return status;
            }
        }

        LoadingStatus::NotLoaded
    }

    /// Enqueue a resource request to be handled by the resource system.
    pub(crate) fn queue_resource_request(
        &mut self,
        request: ResourceRequest,
        options: ResourceLoadOptions,
    ) {
        self.pending_requests.push(QueuedResourceRequest { request, options });
    }

    /// Drain pending resource requests for this frame.
    pub(crate) fn take_pending_resource_requests(&mut self) -> Vec<QueuedResourceRequest> {
        std::mem::take(&mut self.pending_requests)
    }

    /// Returns the cached status signal for `path`, creating it with `initial` if it doesn't exist.
    pub(crate) fn status_signal(
        &mut self,
        path: String,
        initial: LoadingStatus,
    ) -> Signal<LoadingStatus> {
        let status_scope = self.status_scope;
        *self.loading_status.entry(path).or_insert_with(|| status_scope.create_signal(initial))
    }

    /// Update the loading status of a resource path.
    pub(crate) fn set_resource_status(&mut self, path: impl Into<String>, status: LoadingStatus) {
        // Get or create the signal for this path
        let signal = self.status_signal(path.into(), status);
        // Update the signal - this will notify any observers (Memos, Bindings)
        signal.set_if_changed(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Entity;
    use hashbrown::HashSet;

    fn test_image() -> skia_safe::Image {
        skia_safe::Image::from_encoded(unsafe {
            skia_safe::Data::new_bytes(include_bytes!("../../resources/images/broken_image.png"))
        })
        .unwrap()
    }

    fn stored_image(
        policy: ImageRetentionPolicy,
        used: bool,
        observers: HashSet<Entity>,
    ) -> StoredImage {
        StoredImage {
            image: ImageOrSvg::Image(test_image()),
            retention_policy: policy,
            used,
            dirty: false,
            observers,
        }
    }

    #[test]
    fn add_translation_returns_error_for_invalid_ftl() {
        let mut manager = ResourceManager::new();

        // Invalid FTL: unclosed placeable
        let res = manager.add_translation("en-US".parse().unwrap(), "hello = { $name".to_string());

        assert!(matches!(res, Err(TranslationError::InvalidFtl(_))));
    }

    #[test]
    fn translation_locales_prefers_exact_then_default() {
        let mut manager = ResourceManager::new();

        manager.add_translation("fr".parse().unwrap(), "hello = Bonjour".to_string()).unwrap();

        let locales = manager.translation_locales(&"fr".parse().unwrap());

        assert_eq!(locales.first(), Some(&"fr".parse().unwrap()));
        assert!(locales.contains(&LanguageIdentifier::default()));
    }

    #[test]
    fn translation_locales_falls_back_to_default_when_no_locale_matches() {
        let manager = ResourceManager::new();

        let locales = manager.translation_locales(&"zz-ZZ".parse().unwrap());

        assert_eq!(locales, vec![LanguageIdentifier::default()]);
    }

    #[test]
    fn current_translation_falls_back_to_registered_bundle_when_requested_locale_missing() {
        let mut manager = ResourceManager::new();

        manager.add_translation("en-US".parse().unwrap(), "hello = Hello".to_string()).unwrap();

        let bundle = manager.current_translation(&"zz-ZZ".parse().unwrap());

        assert!(bundle.get_message("hello").is_some());
    }

    #[test]
    fn current_translation_returns_registered_bundle_for_exact_match() {
        let mut manager = ResourceManager::new();

        manager.add_translation("fr".parse().unwrap(), "hello = Bonjour".to_string()).unwrap();

        let bundle = manager.current_translation(&"fr".parse().unwrap());
        let message = bundle.get_message("hello");

        assert!(message.is_some());
    }

    #[test]
    fn current_translation_returns_empty_default_when_no_translations_registered() {
        let manager = ResourceManager::new();

        // No `add_translation` call. The only entry in `translations` is the seeded empty
        // default. A miss must not panic — it falls back to that default bundle.
        let bundle = manager.current_translation(&"zz-ZZ".parse().unwrap());

        assert!(bundle.get_message("hello").is_none());
    }

    fn format_datetime(
        millis: i64,
        options: &[(&'static str, &'static str)],
    ) -> FluentValue<'static> {
        let mut args = FluentArgs::new();
        for (key, value) in options {
            args.set(*key, *value);
        }
        fluent_datetime(&[FluentValue::from(millis)], &args)
    }

    fn string_value(text: &str) -> FluentValue<'static> {
        FluentValue::String(text.to_owned().into())
    }

    #[test]
    fn datetime_without_options_uses_the_default_pattern() {
        assert_eq!(format_datetime(0, &[]), string_value("1970-01-01 00:00:00"));
        assert_eq!(format_datetime(1_700_000_000_000, &[]), string_value("2023-11-14 22:13:20"));
    }

    #[test]
    fn datetime_formats_before_the_epoch_and_drops_sub_second_millis() {
        assert_eq!(format_datetime(-1, &[]), string_value("1969-12-31 23:59:59"));
        assert_eq!(format_datetime(1_700_000_000_999, &[]), string_value("2023-11-14 22:13:20"));
    }

    #[test]
    fn datetime_formats_date_options() {
        assert_eq!(
            format_datetime(
                1_700_000_000_000,
                &[("weekday", "long"), ("month", "long"), ("day", "numeric"), ("year", "numeric")],
            ),
            string_value("Tuesday November 14 2023")
        );
        assert_eq!(
            format_datetime(
                1_700_000_000_000,
                &[
                    ("weekday", "short"),
                    ("month", "short"),
                    ("day", "2-digit"),
                    ("year", "2-digit")
                ],
            ),
            string_value("Tue Nov 14 23")
        );
        assert_eq!(
            format_datetime(
                1_704_067_200_000,
                &[("month", "numeric"), ("day", "numeric"), ("year", "numeric")],
            ),
            string_value("1 1 2024")
        );
        assert_eq!(
            format_datetime(
                1_704_067_200_000,
                &[("month", "2-digit"), ("day", "2-digit"), ("year", "numeric")],
            ),
            string_value("01 01 2024")
        );
    }

    #[test]
    fn datetime_formats_time_options() {
        assert_eq!(
            format_datetime(
                1_704_067_200_000 + (5 * 60 + 7) * 60_000,
                &[("hour", "numeric"), ("minute", "numeric")],
            ),
            string_value("5:7")
        );
        assert_eq!(
            format_datetime(
                1_704_067_200_000 + (5 * 60 + 7) * 60_000,
                &[
                    ("month", "short"),
                    ("day", "numeric"),
                    ("hour", "2-digit"),
                    ("minute", "2-digit")
                ],
            ),
            string_value("Jan 1 05:07")
        );
    }

    #[test]
    fn datetime_accepts_numeric_strings_and_rejects_other_values() {
        let args = FluentArgs::new();
        assert_eq!(
            fluent_datetime(&[string_value("1700000000000")], &args),
            string_value("2023-11-14 22:13:20")
        );
        assert_eq!(
            fluent_datetime(&[string_value("1.7e12")], &args),
            string_value("2023-11-14 22:13:20")
        );
        assert!(matches!(
            fluent_datetime(&[string_value("not a number")], &args),
            FluentValue::Error
        ));
        assert!(matches!(fluent_datetime(&[string_value("")], &args), FluentValue::Error));
        assert!(matches!(fluent_datetime(&[FluentValue::None], &args), FluentValue::Error));
        assert!(matches!(fluent_datetime(&[], &args), FluentValue::Error));
    }

    #[test]
    fn datetime_rejects_milliseconds_outside_the_supported_range() {
        let args = FluentArgs::new();
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(i64::MAX)], &args),
            FluentValue::Error
        ));
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(i64::MIN)], &args),
            FluentValue::Error
        ));
    }

    #[test]
    fn datetime_range_ends_at_the_edges_of_a_timestamp() {
        let max = Timestamp::MAX.as_millisecond();
        let min = Timestamp::MIN.as_millisecond();

        assert_eq!(format_datetime(max, &[]), string_value("9999-12-30 22:00:00"));
        assert!(matches!(format_datetime(max + 1, &[]), FluentValue::Error));
        assert_eq!(format_datetime(min, &[]), string_value("-9999-01-02 01:59:59"));
        assert!(matches!(format_datetime(min - 1, &[]), FluentValue::Error));
    }

    #[test]
    fn datetime_accepts_fractional_milliseconds() {
        let args = FluentArgs::new();
        assert_eq!(
            fluent_datetime(&[FluentValue::from(1_700_000_000_000.5)], &args),
            string_value("2023-11-14 22:13:20")
        );
        assert_eq!(
            fluent_datetime(&[string_value("1700000000000.5")], &args),
            string_value("2023-11-14 22:13:20")
        );
    }

    #[test]
    fn datetime_rounds_negative_fractional_milliseconds_toward_negative_infinity() {
        let args = FluentArgs::new();
        assert_eq!(
            fluent_datetime(&[FluentValue::from(-0.5)], &args),
            string_value("1969-12-31 23:59:59")
        );
        assert_eq!(
            fluent_datetime(&[FluentValue::from(-1_000.5)], &args),
            string_value("1969-12-31 23:59:58")
        );
        assert_eq!(
            fluent_datetime(&[string_value("-0.5")], &args),
            string_value("1969-12-31 23:59:59")
        );
    }

    #[test]
    fn datetime_range_edges_apply_to_fractional_milliseconds() {
        let args = FluentArgs::new();
        let max = Timestamp::MAX.as_millisecond() as f64;
        let min = Timestamp::MIN.as_millisecond() as f64;

        assert_eq!(
            fluent_datetime(&[FluentValue::from(max + 0.5)], &args),
            string_value("9999-12-30 22:00:00")
        );
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(min - 0.5)], &args),
            FluentValue::Error
        ));
    }

    #[test]
    fn datetime_rejects_nan() {
        let args = FluentArgs::new();
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(f64::NAN)], &args),
            FluentValue::Error
        ));
        assert!(matches!(fluent_datetime(&[string_value("NaN")], &args), FluentValue::Error));
    }

    #[test]
    fn datetime_rejects_infinity() {
        let args = FluentArgs::new();
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(f64::INFINITY)], &args),
            FluentValue::Error
        ));
        assert!(matches!(
            fluent_datetime(&[FluentValue::from(f64::NEG_INFINITY)], &args),
            FluentValue::Error
        ));
        assert!(matches!(fluent_datetime(&[string_value("inf")], &args), FluentValue::Error));
        assert!(matches!(fluent_datetime(&[string_value("-inf")], &args), FluentValue::Error));
    }

    #[test]
    fn datetime_rejects_the_last_day_of_year_9999() {
        // 9999-12-31 12:00:00 UTC is past the last instant a timestamp holds.
        assert!(matches!(format_datetime(253_402_257_600_000, &[]), FluentValue::Error));
        assert_eq!(format_datetime(253_402_207_199_000, &[]), string_value("9999-12-30 21:59:59"));
    }

    #[test]
    fn datetime_formats_negative_years() {
        // 0000-06-15, -0001-06-15 and -9999-06-15 at noon UTC.
        let year_zero = -62_152_833_600_000;
        let year_minus_one = -62_184_456_000_000;
        let year_minus_9999 = -377_690_817_600_000;

        assert_eq!(format_datetime(year_zero, &[("year", "numeric")]), string_value("0000"));
        assert_eq!(format_datetime(year_zero, &[("year", "2-digit")]), string_value("00"));
        assert_eq!(format_datetime(year_minus_one, &[("year", "numeric")]), string_value("-001"));
        assert_eq!(format_datetime(year_minus_one, &[("year", "2-digit")]), string_value("-1"));
        assert_eq!(format_datetime(year_minus_9999, &[("year", "numeric")]), string_value("-9999"));
        assert_eq!(format_datetime(year_minus_9999, &[("year", "2-digit")]), string_value("-99"));
    }

    #[test]
    fn number_accepts_numeric_strings_and_rejects_other_values() {
        let args = FluentArgs::new();
        assert_eq!(fluent_number(&[string_value("1234")], &args), FluentValue::from(1234.0));
        assert_eq!(fluent_number(&[string_value("-12")], &args), FluentValue::from(-12.0));
        assert_eq!(fluent_number(&[string_value("1e3")], &args), FluentValue::from(1000.0));
        assert!(matches!(fluent_number(&[string_value("abc")], &args), FluentValue::Error));
        assert!(matches!(fluent_number(&[string_value("")], &args), FluentValue::Error));
        assert!(matches!(fluent_number(&[string_value(" 5")], &args), FluentValue::Error));
        assert!(matches!(fluent_number(&[string_value("1,234")], &args), FluentValue::Error));
        assert!(matches!(fluent_number(&[FluentValue::None], &args), FluentValue::Error));
        assert!(matches!(fluent_number(&[], &args), FluentValue::Error));
    }

    #[test]
    fn number_merges_named_options_into_a_numeric_string() {
        let mut args = FluentArgs::new();
        args.set("minimumFractionDigits", 3);
        let FluentValue::Number(number) = fluent_number(&[string_value("2.5")], &args) else {
            panic!("expected a number");
        };
        assert_eq!(number.as_string(), "2.500");
    }

    #[test]
    fn number_passes_nan_and_infinite_strings_through_like_numbers() {
        let args = FluentArgs::new();
        let FluentValue::Number(nan) = fluent_number(&[string_value("NaN")], &args) else {
            panic!("expected a number");
        };
        assert!(nan.value.is_nan());
        assert_eq!(fluent_number(&[string_value("inf")], &args), FluentValue::from(f64::INFINITY));
        assert_eq!(
            fluent_number(&[string_value("-inf")], &args),
            FluentValue::from(f64::NEG_INFINITY)
        );
    }

    fn format_number_message(ftl: &str, value: &'static str) -> String {
        let mut bundle = make_bundle("en-US".parse().unwrap());
        bundle.add_resource(FluentResource::try_new(ftl.to_owned()).unwrap()).unwrap();
        let mut args = FluentArgs::new();
        args.set("value", value);
        let pattern = bundle.get_message("message").unwrap().value().unwrap();
        let mut errors = Vec::new();
        bundle.format_pattern(pattern, Some(&args), &mut errors).into_owned()
    }

    #[test]
    fn number_shows_an_error_in_a_message_for_a_string_that_is_not_a_number() {
        let ftl = "message = { NUMBER($value) }";
        assert_eq!(format_number_message(ftl, "abc"), "NUMBER()");
        assert_eq!(format_number_message(ftl, "42"), "42");
    }

    #[test]
    fn number_selects_the_default_variant_for_a_string_that_is_not_a_number() {
        let ftl = "message = { NUMBER($value) ->\n    [0] No items\n   *[other] Some items\n}";
        assert_eq!(format_number_message(ftl, "abc"), "Some items");
        assert_eq!(format_number_message(ftl, "0"), "No items");
    }

    #[test]
    fn report_localization_issue_does_not_panic() {
        let manager = ResourceManager::new();
        manager.report_localization_issue(LocalizationIssue::MissingMessage {
            key: "missing-key".to_string(),
            requested_locale: "en-US".to_string(),
        });
    }

    #[test]
    fn evict_unused_images_keeps_used_one_frame_images() {
        let mut manager = ResourceManager::new();

        let used_id = manager.image_id_manager.create();
        manager.images.insert(
            used_id,
            stored_image(ImageRetentionPolicy::DropWhenUnusedForOneFrame, true, HashSet::new()),
        );

        let unused_id = manager.image_id_manager.create();
        manager.images.insert(
            unused_id,
            stored_image(ImageRetentionPolicy::DropWhenUnusedForOneFrame, false, HashSet::new()),
        );

        manager.evict_unused_images();

        assert!(manager.images.contains_key(&used_id));
        assert!(!manager.images.contains_key(&unused_id));
    }

    #[test]
    fn evict_unused_images_clears_status_for_evicted_paths() {
        let mut manager = ResourceManager::new();

        let id = manager.image_id_manager.create();
        let name = "my-image".to_string();
        let path = "test://evicted-image".to_string();

        manager.images.insert(
            id,
            stored_image(ImageRetentionPolicy::DropWhenNoObservers, false, HashSet::new()),
        );
        // image_ids is keyed by name; image_sources maps name → source path.
        manager.image_ids.insert(name.clone(), id);
        manager.image_sources.insert(name.clone(), path.clone());
        manager.set_resource_status(path.clone(), LoadingStatus::Loaded);

        manager.evict_unused_images();

        assert!(!manager.image_ids.contains_key(&name));
        assert!(!manager.image_sources.contains_key(&name));
        assert_eq!(manager.resource_status(&path), LoadingStatus::NotLoaded);
    }
}
