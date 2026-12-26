//! Protected video. Windows comes with PlayReady, which pages reach through the Encrypted Media
//! Extensions. This asks Windows about it and makes its content decryption modules (CDMs).
//! The objects that pages use are in the web scripts.

use crate::canvas::{Work, function};
use boa_engine::object::JsObject;
use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer, JsUint8Array};

fn block(bytes: Vec<u8>) -> AlignedVec<u8> {
    AlignedVec::from_slice(64, &bytes)
}
use boa_engine::{Context, JsArgs, JsData, JsResult, JsValue, js_string};
use boa_gc::{Finalize, Trace};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IStream,
};
use windows::Win32::System::Variant::VARENUM;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSCreateMemoryPropertyStore};
use windows_core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, Ref, implement};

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
pub struct Module {
    #[unsafe_ignore_trace]
    module: mf::IMFContentDecryptionModule,
    /// Kept alive as long as the module, which uses it.
    #[unsafe_ignore_trace]
    #[allow(dead_code)]
    host_app: Option<mf::IMFPMPHostApp>,
}

// SAFETY: Microsoft documents the content decryption module as free-threaded.
unsafe impl Send for Module {}

/// Lets PlayReady start the parts that run in its protected process.
#[implement(mf::IMFPMPHostApp)]
struct HostApp(mf::IMFPMPHost);

// These aren't in the Windows bindings yet.
const CLSID_EME_STORE_ACTIVATE: GUID = GUID::from_u128(0x2df7b51e_797b_4d06_be71_d14a52cf8421);
const GUID_CLASS_NAME: GUID = GUID::from_u128(0x77631a31_e5e7_4785_bf17_20f57b224802);
const GUID_OBJECT_STREAM: GUID = GUID::from_u128(0x3e73735c_e6c0_481d_8260_ee5db1343b5f);

impl mf::IMFPMPHostApp_Impl for HostApp_Impl {
    fn LockProcess(&self) -> windows_core::Result<()> {
        // SAFETY: a plain call.
        unsafe { self.0.LockProcess() }
    }

    fn UnlockProcess(&self) -> windows_core::Result<()> {
        // SAFETY: a plain call.
        unsafe { self.0.UnlockProcess() }
    }

    fn ActivateClassById(
        &self,
        id: &PCWSTR,
        stream: Ref<IStream>,
        riid: *const GUID,
        object: *mut *mut core::ffi::c_void,
    ) -> windows_core::Result<()> {
        use windows::Win32::System::Com::STATFLAG_NONAME;
        use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
        // SAFETY: plain calls into Windows, with objects that live long enough.
        unsafe {
            let mut wishes = None;
            mf::MFCreateAttributes(&raw mut wishes, 3)?;
            let wishes = wishes.ok_or_else(windows_core::Error::empty)?;
            wishes.SetString(&GUID_CLASS_NAME, *id)?;
            if let Some(stream) = stream.as_ref() {
                let mut stat = Default::default();
                stream.Stat(&mut stat, STATFLAG_NONAME)?;
                let mut blob = vec![0u8; stat.cbSize as usize];
                let mut read = 0u32;
                let _ = stream.Read(blob.as_mut_ptr().cast(), blob.len() as u32, Some(&mut read));
                blob.truncate(read as usize);
                wishes.SetBlob(&GUID_OBJECT_STREAM, &blob)?;
            }
            let output = CreateStreamOnHGlobal(
                windows::Win32::Foundation::HGLOBAL(std::ptr::null_mut()),
                true,
            )?;
            mf::MFSerializeAttributesToStream(&wishes, 0, &output)?;
            output.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None)?;
            let activator: mf::IMFActivate = self
                .0
                .CreateObjectByCLSID(&CLSID_EME_STORE_ACTIVATE, &output)?;
            (Interface::vtable(&activator).ActivateObject)(
                Interface::as_raw(&activator),
                riid,
                object,
            )
            .ok()
        }
    }
}

fn host_app(module: &mf::IMFContentDecryptionModule) -> Option<mf::IMFPMPHostApp> {
    let service: mf::IMFGetService = module.cast().ok()?;
    // SAFETY: a plain query.
    let host: mf::IMFPMPHost =
        unsafe { service.GetService(&mf::MF_CONTENTDECRYPTIONMODULE_SERVICE) }.ok()?;
    let app: mf::IMFPMPHostApp = HostApp(host).into();
    // SAFETY: the app lives as long as the module.
    unsafe { module.SetPMPHostApp(&app) }.ok()?;
    Some(app)
}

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
    let host_app = host_app(&module);
    Some(Module { module, host_app })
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

// --- Sessions -----------------------------------------------------------------

/// Something PlayReady told a session.
enum Notice {
    Message {
        kind: &'static str,
        bytes: Vec<u8>,
        url: String,
    },
    Statuses,
}

fn message_kind(kind: mf::MF_MEDIAKEYSESSION_MESSAGETYPE) -> &'static str {
    match kind {
        mf::MF_MEDIAKEYSESSION_MESSAGETYPE_LICENSE_RENEWAL => "license-renewal",
        mf::MF_MEDIAKEYSESSION_MESSAGETYPE_LICENSE_RELEASE => "license-release",
        mf::MF_MEDIAKEYSESSION_MESSAGETYPE_INDIVIDUALIZATION_REQUEST => "individualization-request",
        _ => "license-request",
    }
}

fn status_name(status: mf::MF_MEDIAKEY_STATUS) -> &'static str {
    match status {
        mf::MF_MEDIAKEY_STATUS_EXPIRED => "expired",
        mf::MF_MEDIAKEY_STATUS_OUTPUT_DOWNSCALED => "output-downscaled",
        mf::MF_MEDIAKEY_STATUS_OUTPUT_NOT_ALLOWED => "output-not-allowed",
        mf::MF_MEDIAKEY_STATUS_STATUS_PENDING => "status-pending",
        mf::MF_MEDIAKEY_STATUS_INTERNAL_ERROR => "internal-error",
        mf::MF_MEDIAKEY_STATUS_RELEASED => "released",
        mf::MF_MEDIAKEY_STATUS_OUTPUT_RESTRICTED => "output-restricted",
        _ => "usable",
    }
}

type Notices = Arc<Mutex<Vec<Notice>>>;

/// Hears from PlayReady about one session.
#[implement(mf::IMFContentDecryptionModuleSessionCallbacks)]
struct Hear(Notices);

impl mf::IMFContentDecryptionModuleSessionCallbacks_Impl for Hear_Impl {
    fn KeyMessage(
        &self,
        kind: mf::MF_MEDIAKEYSESSION_MESSAGETYPE,
        message: *const u8,
        size: u32,
        url: &PCWSTR,
    ) -> windows_core::Result<()> {
        let bytes = if message.is_null() || size == 0 {
            Vec::new()
        } else {
            // SAFETY: PlayReady gives size bytes that live until this returns.
            unsafe { std::slice::from_raw_parts(message, size as usize) }.to_vec()
        };
        // SAFETY: a string that ends in zero, or null.
        let url = unsafe { url.to_string() }.unwrap_or_default();
        self.0
            .lock()
            .expect("no panics while held")
            .push(Notice::Message {
                kind: message_kind(kind),
                bytes,
                url,
            });
        Ok(())
    }

    fn KeyStatusChanged(&self) -> windows_core::Result<()> {
        self.0
            .lock()
            .expect("no panics while held")
            .push(Notice::Statuses);
        Ok(())
    }
}

/// A session of a content decryption module, as a page uses it.
#[derive(Trace, Finalize, JsData)]
pub struct Session {
    #[unsafe_ignore_trace]
    session: mf::IMFContentDecryptionModuleSession,
    #[unsafe_ignore_trace]
    notices: Notices,
    #[unsafe_ignore_trace]
    #[allow(dead_code)]
    hear: mf::IMFContentDecryptionModuleSessionCallbacks,
}

// SAFETY: Microsoft documents the content decryption module as free-threaded.
unsafe impl Send for Session {}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Takes a string that COM allocated.
fn take_string(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: COM gives a string that ends in zero.
    let owned = unsafe { text.to_string() }.unwrap_or_default();
    // SAFETY: it was allocated by COM.
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    owned
}

fn session_of(arguments: &[JsValue]) -> Option<JsObject> {
    let object = arguments.get_or_undefined(0).as_object()?;
    object.downcast_ref::<Session>()?;
    Some(object)
}

/// The bytes a page gave, from an ArrayBuffer or a view of one.
fn bytes_of(value: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    let object = value
        .as_object()
        .ok_or_else(|| super::wrong("The license data has to be bytes"))?;
    if let Ok(view) = JsUint8Array::from_object(object.clone()) {
        let (from, long) = (view.byte_offset(context)?, view.byte_length(context)?);
        let whole = view.buffer(context)?;
        let whole = whole
            .as_object()
            .ok_or_else(|| super::wrong("The license data has to be bytes"))?;
        let whole = JsArrayBuffer::from_object(whole)?;
        let data = whole
            .data()
            .ok_or_else(|| super::wrong("The license data is gone"))?;
        return Ok(data
            .get(from..from + long)
            .ok_or_else(|| super::wrong("The license data is gone"))?
            .to_vec());
    }
    let whole = JsArrayBuffer::from_object(object)?;
    let data = whole
        .data()
        .ok_or_else(|| super::wrong("The license data is gone"))?;
    Ok(data.to_vec())
}

fn text_of(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<String> {
    Ok(arguments
        .get_or_undefined(at)
        .to_string(context)?
        .to_std_string_escaped())
}

fn error_text(error: windows_core::Error) -> boa_engine::JsError {
    boa_engine::JsNativeError::typ()
        .with_message(format!("PlayReady refused this ({})", error.code().0))
        .into()
}

/// session(module): a temporary session of this module, or null.
fn session_js(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let Some(module) = arguments
        .get_or_undefined(0)
        .as_object()
        .filter(|object| object.downcast_ref::<Module>().is_some())
    else {
        return Ok(JsValue::null());
    };
    let module = module.downcast_ref::<Module>().expect("checked above");
    let notices: Notices = Arc::default();
    let hear: mf::IMFContentDecryptionModuleSessionCallbacks = Hear(Arc::clone(&notices)).into();
    // SAFETY: the callbacks live as long as the session.
    let session = unsafe {
        module
            .module
            .CreateSession(mf::MF_MEDIAKEYSESSION_TYPE_TEMPORARY, &hear)
    };
    Ok(match session {
        Ok(session) => JsObject::from_proto_and_data(
            None,
            Session {
                session,
                notices,
                hear,
            },
        )
        .into(),
        Err(_) => JsValue::null(),
    })
}

fn with_session<T>(arguments: &[JsValue], work: impl FnOnce(&Session) -> T) -> Option<T> {
    let object = session_of(arguments)?;
    let session = object.downcast_ref::<Session>()?;
    Some(work(&session))
}

/// generate(session, initDataType, initData): asks PlayReady for a license request.
fn generate_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let kind = wide(&text_of(arguments, 1, context)?);
    let data = bytes_of(arguments.get_or_undefined(2), context)?;
    let result = with_session(arguments, |session| {
        // SAFETY: the string and the bytes live until the call returns.
        unsafe {
            session
                .session
                .GenerateRequest(PCWSTR(kind.as_ptr()), &data)
        }
    });
    match result {
        Some(Ok(())) => Ok(JsValue::undefined()),
        Some(Err(error)) => Err(error_text(error)),
        None => Err(super::wrong("This isn't a session")),
    }
}

/// update(session, response): gives PlayReady the license server's answer.
fn update_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let data = bytes_of(arguments.get_or_undefined(1), context)?;
    let result = with_session(arguments, |session| {
        // SAFETY: the bytes live until the call returns.
        unsafe { session.session.Update(&data) }
    });
    match result {
        Some(Ok(())) => Ok(JsValue::undefined()),
        Some(Err(error)) => Err(error_text(error)),
        None => Err(super::wrong("This isn't a session")),
    }
}

/// close(session)
fn close_js(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let _ = with_session(arguments, |session| {
        // SAFETY: a plain call.
        unsafe { session.session.Close() }
    });
    Ok(JsValue::undefined())
}

/// remove(session)
fn remove_js(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let result = with_session(arguments, |session| {
        // SAFETY: a plain call.
        unsafe { session.session.Remove() }
    });
    match result {
        Some(Ok(())) => Ok(JsValue::undefined()),
        Some(Err(error)) => Err(error_text(error)),
        None => Err(super::wrong("This isn't a session")),
    }
}

/// sessionId(session)
fn id_js(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let id = with_session(arguments, |session| {
        // SAFETY: a plain call.
        unsafe { session.session.GetSessionId() }
            .map(take_string)
            .unwrap_or_default()
    })
    .unwrap_or_default();
    Ok(js_string!(id).into())
}

/// expiration(session): milliseconds since 1970, or NaN.
fn expiration_js(_: &JsValue, arguments: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    let when = with_session(arguments, |session| {
        // SAFETY: a plain call.
        unsafe { session.session.GetExpiration() }.unwrap_or(f64::NAN)
    })
    .unwrap_or(f64::NAN);
    Ok(when.into())
}

/// statuses(session): pairs of key id bytes and status names.
fn statuses_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let list = with_session(arguments, |session| {
        let mut statuses: *mut mf::MFMediaKeyStatus = std::ptr::null_mut();
        let mut count = 0u32;
        // SAFETY: PlayReady writes an array that COM allocated.
        let got = unsafe { session.session.GetKeyStatuses(&mut statuses, &mut count) };
        let mut found = Vec::new();
        if got.is_ok() && !statuses.is_null() {
            for at in 0..count as usize {
                // SAFETY: the array has count entries.
                let status = unsafe { &*statuses.add(at) };
                let id = if status.pbKeyId.is_null() {
                    Vec::new()
                } else {
                    // SAFETY: the key id has cbKeyId bytes.
                    unsafe { std::slice::from_raw_parts(status.pbKeyId, status.cbKeyId as usize) }
                        .to_vec()
                };
                found.push((id, status_name(status.eMediaKeyStatus)));
            }
            for at in 0..count as usize {
                // SAFETY: each key id was allocated by COM.
                unsafe { CoTaskMemFree(Some((*statuses.add(at)).pbKeyId.cast())) };
            }
            // SAFETY: the array was allocated by COM.
            unsafe { CoTaskMemFree(Some(statuses.cast())) };
        }
        found
    })
    .unwrap_or_default();
    let array = JsArray::new(context)?;
    for (at, (id, name)) in list.into_iter().enumerate() {
        let pair = JsArray::new(context)?;
        let buffer = JsArrayBuffer::from_byte_block(block(id), context)?;
        pair.set(0, buffer, false, context)?;
        pair.set(1, js_string!(name), false, context)?;
        array.set(at as u32, pair, false, context)?;
    }
    Ok(array.into())
}

/// notices(session): what PlayReady said since the last time, oldest first.
fn notices_js(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let taken = with_session(arguments, |session| {
        std::mem::take(&mut *session.notices.lock().expect("no panics while held"))
    })
    .unwrap_or_default();
    let array = JsArray::new(context)?;
    for (at, notice) in taken.into_iter().enumerate() {
        let item = JsArray::new(context)?;
        match notice {
            Notice::Message { kind, bytes, url } => {
                item.set(0, js_string!("message"), false, context)?;
                item.set(1, js_string!(kind), false, context)?;
                let buffer = JsArrayBuffer::from_byte_block(block(bytes), context)?;
                item.set(2, buffer, false, context)?;
                item.set(3, js_string!(url), false, context)?;
            }
            Notice::Statuses => {
                item.set(0, js_string!("statuses"), false, context)?;
            }
        }
        array.set(at as u32, item, false, context)?;
    }
    Ok(array.into())
}

/// Adds the functions for the encrypted media scripts to the media object.
pub fn add_to(media: &JsObject, context: &mut Context) -> JsResult<()> {
    let all: [(&str, Work); 11] = [
        ("drmSupported", supported_js),
        ("drmModule", module_js),
        ("drmSession", session_js),
        ("drmGenerate", generate_js),
        ("drmUpdate", update_js),
        ("drmClose", close_js),
        ("drmRemove", remove_js),
        ("drmSessionId", id_js),
        ("drmExpiration", expiration_js),
        ("drmStatuses", statuses_js),
        ("drmNotices", notices_js),
    ];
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
