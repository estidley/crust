//! Protected video. Windows comes with PlayReady, which pages reach through the Encrypted Media
//! Extensions. This asks Windows about it and makes its content decryption modules (CDMs).
//! The objects that pages use are in the web scripts.

use crate::canvas::{Work, function};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsArgs, JsData, JsResult, JsValue, js_string};
use boa_gc::{Finalize, Trace};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARENUM;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSCreateMemoryPropertyStore};
use windows_core::{GUID, HSTRING, Interface, PWSTR};

/// Where a CDM keeps what it knows about this computer. It has to exist before the CDM is made.
const STOREPATH: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x77D993B9_BA61_4BB7_92C6_18C86A189C06),
    pid: 2,
};

/// The key systems that Windows answers for with PlayReady.
fn is_playready(key_system: &str) -> bool {
    matches!(
        key_system,
        "com.microsoft.playready"
            | "com.microsoft.playready.recommendation"
            | "com.microsoft.playready.recommendation.3000"
            | "com.microsoft.playready.hardware"
    )
}

fn factory(key_system: &str) -> Option<mf::IMFContentDecryptionModuleFactory> {
    if !is_playready(key_system) {
        return None;
    }
    // SAFETY: once per thread, before anything that needs COM.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: a plain creation.
    let maker: mf::IMFMediaEngineClassFactory = unsafe {
        CoCreateInstance(
            &mf::CLSID_MFMediaEngineClassFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .ok()?;
    let maker: mf::IMFMediaEngineClassFactory4 = maker.cast().ok()?;
    let mut raw = std::ptr::null_mut();
    // SAFETY: the factory writes an interface pointer of the kind asked for.
    unsafe {
        maker.CreateContentDecryptionModuleFactory(
            &HSTRING::from(key_system),
            &mf::IMFContentDecryptionModuleFactory::IID,
            &mut raw,
        )
    }
    .ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: the call above returned this interface.
    Some(unsafe { mf::IMFContentDecryptionModuleFactory::from_raw(raw) })
}

/// Whether Windows has a CDM for this key system that takes pieces of this kind.
/// An empty kind asks about the key system alone.
pub fn supported(key_system: &str, kind: &str) -> bool {
    static ANSWERS: std::sync::Mutex<Vec<(String, String, bool)>> =
        std::sync::Mutex::new(Vec::new());
    let mut answers = ANSWERS.lock().expect("no panics while held");
    if let Some((_, _, answer)) = answers
        .iter()
        .find(|(system, known, _)| system == key_system && known == kind)
    {
        return *answer;
    }
    let answer = factory(key_system).is_some_and(|factory| {
        let system = HSTRING::from(key_system);
        let kind = HSTRING::from(kind);
        // SAFETY: both strings live until the call returns.
        unsafe { factory.IsTypeSupported(&system, &kind) }.as_bool()
    });
    answers.push((key_system.to_owned(), kind.to_owned(), answer));
    answer
}

fn memory_store() -> Option<IPropertyStore> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: a plain creation.
    unsafe { PSCreateMemoryPropertyStore(&IPropertyStore::IID, &mut raw) }.ok()?;
    // SAFETY: the call above returned this interface.
    Some(unsafe { IPropertyStore::from_raw(raw) })
}

/// The folder where PlayReady keeps its data.
fn store_folder() -> PathBuf {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let base = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let folder = base.join("Crust").join("PlayReady");
            let _ = std::fs::create_dir_all(&folder);
            folder
        })
        .clone()
}

/// A content decryption module that pages may use from their own thread.
#[derive(Trace, Finalize, JsData)]
pub struct Module(
    #[unsafe_ignore_trace]
    #[allow(dead_code)]
    mf::IMFContentDecryptionModule,
);

/// Makes a CDM for a key system. None if Windows has none.
fn make(key_system: &str) -> Option<Module> {
    let factory = factory(key_system)?;
    let configuration = memory_store()?;
    let system = HSTRING::from(key_system);
    // SAFETY: the configuration lives until the call returns.
    let access =
        unsafe { factory.CreateContentDecryptionModuleAccess(&system, &[Some(configuration)]) }
            .ok()?;
    let properties = memory_store()?;
    let folder = store_folder();
    let mut wide: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    // The string belongs to wide, not to the variant. Dropping a PROPVARIANT clears it
    // with CoTaskMemFree, which would free memory that Rust allocated, so it isn't dropped.
    let mut value = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: the variant is written as a string that lives until SetValue returns.
    unsafe {
        let inner = &mut value.Anonymous.Anonymous;
        inner.vt = VARENUM(31);
        inner.Anonymous.pwszVal = PWSTR(wide.as_mut_ptr());
        properties.SetValue(&STOREPATH, &*value).ok()?;
    }
    // SAFETY: the properties live until the call returns.
    let module = unsafe { access.CreateContentDecryptionModule(&properties) }.ok()?;
    Some(Module(module))
}

/// supported(keySystem, kind): whether Windows can decrypt this kind with this key system.
fn supported_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key_system = arguments
        .get_or_undefined(0)
        .to_string(context)?
        .to_std_string_escaped();
    let kind = arguments
        .get_or_undefined(1)
        .to_string(context)?
        .to_std_string_escaped();
    Ok(supported(&key_system, &kind).into())
}

/// module(keySystem): a CDM for this key system, or null.
fn module_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key_system = arguments
        .get_or_undefined(0)
        .to_string(context)?
        .to_std_string_escaped();
    Ok(match make(&key_system) {
        Some(module) => JsObject::from_proto_and_data(None, module).into(),
        None => JsValue::null(),
    })
}

/// Adds the functions for the encrypted media scripts to the media object.
pub fn add_to(media: &JsObject, context: &mut Context) -> JsResult<()> {
    let all: [(&str, Work); 2] = [("drmSupported", supported_js), ("drmModule", module_js)];
    for (name, work) in all {
        let function = function(name, 0, work, context);
        media.set(js_string!(name), function, true, context)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_playready_key_systems_are_asked_of_windows() {
        assert!(is_playready("com.microsoft.playready"));
        assert!(is_playready("com.microsoft.playready.recommendation"));
        assert!(!is_playready("com.widevine.alpha"));
        assert!(!is_playready("org.w3.clearkey"));
        assert!(!is_playready(""));
    }

    #[test]
    fn windows_has_playready_for_mp4_but_not_widevine_or_clearkey() {
        assert!(supported("com.microsoft.playready.recommendation", ""));
        assert!(supported(
            "com.microsoft.playready",
            "video/mp4; codecs=\"avc1.640028\""
        ));
        assert!(!supported("com.widevine.alpha", "video/mp4"));
        assert!(!supported("org.w3.clearkey", ""));
    }

    #[test]
    fn a_playready_module_can_be_made() {
        assert!(make("com.microsoft.playready.recommendation").is_some());
        assert!(make("com.widevine.alpha").is_none());
    }
}
