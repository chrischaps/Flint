//! The player's pictures in the gallery (#2352): a script's
//! `save_screenshot(name)` and the `screenshot` action hand their PNG to
//! Android's media store, through JNI, so the picture shows in the
//! gallery under `Pictures/<game id>/`.
//!
//! The frame copy and the encode are the desktop's (`frame_grab.rs`); this
//! is only the write, on the player's picture-writer thread, which attaches
//! to the VM for the one call.
//!
//! - **Android 10 (API 29) and newer**: a row in
//!   `MediaStore.Images.Media.EXTERNAL_CONTENT_URI` with `RELATIVE_PATH` =
//!   `Pictures/<id>` and `IS_PENDING` while the bytes go in, so the gallery
//!   never shows half a picture. No permission is needed for an app's own
//!   images. A name taken is the store's to change (`skein (1).png`); the
//!   path given back is the name it chose.
//! - **Android 8 and 9 (API 26-28)**: the store takes only files there, and
//!   writing in the shared pictures folder needs `WRITE_EXTERNAL_STORAGE`
//!   (declared for those versions alone in the manifest; the person grants
//!   it in the app's settings). With it, the file is written as the desktop
//!   writes one (never over another: `skein-2.png`) and the media scanner
//!   is told of it. Without it, the script hears `screenshot_failed` saying
//!   so.

use flint_player::{StoreAsk, StoredPicture};
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::path::Path;
use std::sync::OnceLock;

/// The VM and the application's context, kept from `android_main`.
struct Gallery {
    vm: JavaVM,
    context: GlobalRef,
}

static GALLERY: OnceLock<Gallery> = OnceLock::new();

/// `Environment.DIRECTORY_PICTURES`.
const PICTURES: &str = "Pictures";
/// The images' `MediaStore.MediaColumns` this writes and reads.
const DISPLAY_NAME: &str = "_display_name";
const MIME_TYPE: &str = "mime_type";
const RELATIVE_PATH: &str = "relative_path";
const IS_PENDING: &str = "is_pending";
/// `Build.VERSION_CODES.Q`: `RELATIVE_PATH` and `IS_PENDING`.
const Q: i32 = 29;

/// Keep the VM and the application context for the writer thread. Called
/// once from `android_main`; a failure is logged and the store then refuses
/// each picture with the reason.
pub fn init(app: &android_activity::AndroidApp) {
    let found = (|| -> Result<Gallery, String> {
        // SAFETY: the pointers are the process's VM and the activity's
        // global reference, alive while `android_main` runs
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
        let context = {
            let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
            let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
            let context = env
                .call_method(
                    &activity,
                    "getApplicationContext",
                    "()Landroid/content/Context;",
                    &[],
                )
                .and_then(|v| v.l())
                .map_err(|e| Fail::from(e).say(&mut env))?;
            env.new_global_ref(context).map_err(|e| e.to_string())?
        };
        Ok(Gallery { vm, context })
    })();
    match found {
        Ok(gallery) => {
            let _ = GALLERY.set(gallery);
        }
        Err(why) => log::error!("Pictures: the media store can't be reached: {why}"),
    }
}

/// The [`flint_player::PictureStore`]: keep `ask.png` in the gallery.
pub fn keep(ask: &StoreAsk<'_>) -> Result<StoredPicture, String> {
    let gallery = GALLERY
        .get()
        .ok_or("the media store can't be reached (no application context)")?;
    let mut env = gallery
        .vm
        .attach_current_thread()
        .map_err(|e| format!("the picture writer can't reach Java: {e}"))?;
    let context = gallery.context.as_obj();
    let kept = env.with_local_frame(32, |env| -> Result<StoredPicture, Fail> {
        let sdk = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        if sdk >= Q {
            insert(env, context, ask)
        } else {
            write_shared(env, context, ask)
        }
    });
    kept.map_err(|fail| fail.say(&mut env))
}

/// Android 10 and newer: a pending row, its bytes, then the row published.
fn insert(env: &mut JNIEnv, context: &JObject, ask: &StoreAsk<'_>) -> Result<StoredPicture, Fail> {
    let resolver = env
        .call_method(
            context,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )?
        .l()?;
    let file_name = format!("{}.png", ask.stem);
    let folder = format!("{PICTURES}/{}", ask.folder);
    let values = env.new_object("android/content/ContentValues", "()V", &[])?;
    put_text(env, &values, DISPLAY_NAME, &file_name)?;
    put_text(env, &values, MIME_TYPE, "image/png")?;
    put_text(env, &values, RELATIVE_PATH, &folder)?;
    put_int(env, &values, IS_PENDING, 1)?;
    let images = env
        .get_static_field(
            "android/provider/MediaStore$Images$Media",
            "EXTERNAL_CONTENT_URI",
            "Landroid/net/Uri;",
        )?
        .l()?;
    let uri = env
        .call_method(
            &resolver,
            "insert",
            "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
            &[JValue::Object(&images), JValue::Object(&values)],
        )?
        .l()?;
    if uri.is_null() {
        return Err(Fail::Said(
            "the media store refused the picture (it made no row)".into(),
        ));
    }
    let published = write_row(env, &resolver, &uri, ask.png).and_then(|()| {
        env.call_method(&values, "clear", "()V", &[])?;
        put_int(env, &values, IS_PENDING, 0)?;
        let null = JObject::null();
        env.call_method(
            &resolver,
            "update",
            "(Landroid/net/Uri;Landroid/content/ContentValues;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(&uri),
                JValue::Object(&values),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )?;
        Ok(())
    });
    if let Err(fail) = published {
        // Take the half-made row away, so the gallery keeps no empty one
        let why = fail.say(env);
        let null = JObject::null();
        let _ = env.call_method(
            &resolver,
            "delete",
            "(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(&uri),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        );
        let _ = thrown(env);
        return Err(Fail::Said(why));
    }
    let uri_text = env
        .call_method(&uri, "toString", "()Ljava/lang/String;", &[])?
        .l()?;
    let uri_text = text(env, uri_text)?;
    // Where the store put it, as it says: the name it chose, if ours was
    // taken. Asked for, not assumed; our own names stand in if it won't say
    let path = match named(env, &resolver, &uri) {
        Ok(Some(path)) => path,
        Ok(None) => format!("{folder}/{file_name}"),
        Err(fail) => {
            log::warn!(
                "Pictures: the media store kept {uri_text} but didn't say where: {}",
                fail.say(env)
            );
            format!("{folder}/{file_name}")
        }
    };
    Ok(StoredPicture {
        path,
        uri: Some(uri_text),
    })
}

/// The PNG into the store's row, the stream closed whatever happened.
fn write_row(env: &mut JNIEnv, resolver: &JObject, uri: &JObject, png: &[u8]) -> Result<(), Fail> {
    let out = env
        .call_method(
            resolver,
            "openOutputStream",
            "(Landroid/net/Uri;)Ljava/io/OutputStream;",
            &[JValue::Object(uri)],
        )?
        .l()?;
    if out.is_null() {
        return Err(Fail::Said(
            "the media store gave no stream to write the picture to".into(),
        ));
    }
    let bytes = env.byte_array_from_slice(png)?;
    let wrote = env
        .call_method(&out, "write", "([B)V", &[JValue::Object(&bytes)])
        .map(drop)
        .map_err(|e| Fail::from(e).say(env));
    let closed = env
        .call_method(&out, "close", "()V", &[])
        .map(drop)
        .map_err(|e| Fail::from(e).say(env));
    wrote.and(closed).map_err(Fail::Said)
}

/// The row's `relative_path` and `_display_name`: `Pictures/Skein/skein.png`.
fn named(env: &mut JNIEnv, resolver: &JObject, uri: &JObject) -> Result<Option<String>, Fail> {
    let string = env.find_class("java/lang/String")?;
    let columns = env.new_object_array(2, &string, JObject::null())?;
    let path_column = env.new_string(RELATIVE_PATH)?;
    let name_column = env.new_string(DISPLAY_NAME)?;
    env.set_object_array_element(&columns, 0, &path_column)?;
    env.set_object_array_element(&columns, 1, &name_column)?;
    let null = JObject::null();
    let cursor = env
        .call_method(
            resolver,
            "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[
                JValue::Object(uri),
                JValue::Object(&columns),
                JValue::Object(&null),
                JValue::Object(&null),
                JValue::Object(&null),
            ],
        )?
        .l()?;
    if cursor.is_null() {
        return Ok(None);
    }
    let read = (|| -> Result<Option<String>, Fail> {
        if !env.call_method(&cursor, "moveToFirst", "()Z", &[])?.z()? {
            return Ok(None);
        }
        let column = |env: &mut JNIEnv, n: i32| -> Result<String, Fail> {
            let value = env
                .call_method(
                    &cursor,
                    "getString",
                    "(I)Ljava/lang/String;",
                    &[JValue::Int(n)],
                )?
                .l()?;
            text(env, value)
        };
        let folder = column(env, 0)?;
        let name = column(env, 1)?;
        Ok(Some(format!("{}/{name}", folder.trim_end_matches('/'))))
    })();
    let read = read.map_err(|fail| Fail::Said(fail.say(env)));
    let _ = env.call_method(&cursor, "close", "()V", &[]);
    let _ = thrown(env);
    read
}

/// Android 8 and 9: the file in the shared pictures folder, written as the
/// desktop writes one, then the media scanner told of it.
fn write_shared(
    env: &mut JNIEnv,
    context: &JObject,
    ask: &StoreAsk<'_>,
) -> Result<StoredPicture, Fail> {
    let permission = env.new_string("android.permission.WRITE_EXTERNAL_STORAGE")?;
    let granted = env
        .call_method(
            context,
            "checkSelfPermission",
            "(Ljava/lang/String;)I",
            &[JValue::Object(&permission)],
        )?
        .i()?;
    // PackageManager.PERMISSION_GRANTED
    if granted != 0 {
        return Err(Fail::Said(
            "Android 9 and older let a game put a picture in the gallery only with the storage \
             permission, which this app hasn't been given (Settings, Apps, the game, Permissions)"
                .into(),
        ));
    }
    let directory = env.new_string(PICTURES)?;
    let pictures = env
        .call_static_method(
            "android/os/Environment",
            "getExternalStoragePublicDirectory",
            "(Ljava/lang/String;)Ljava/io/File;",
            &[JValue::Object(&directory)],
        )?
        .l()?;
    let root = env
        .call_method(&pictures, "getAbsolutePath", "()Ljava/lang/String;", &[])?
        .l()?;
    let root = text(env, root)?;
    let path = flint_player::write_picture(&Path::new(&root).join(ask.folder), ask.stem, ask.png)
        .map_err(Fail::Said)?;
    let shown = path.to_string_lossy().into_owned();
    let scanned = (|| -> Result<(), Fail> {
        let string = env.find_class("java/lang/String")?;
        let file = env.new_string(&shown)?;
        let paths = env.new_object_array(1, &string, &file)?;
        let png = env.new_string("image/png")?;
        let types = env.new_object_array(1, &string, &png)?;
        let null = JObject::null();
        env.call_static_method(
            "android/media/MediaScannerConnection",
            "scanFile",
            "(Landroid/content/Context;[Ljava/lang/String;[Ljava/lang/String;Landroid/media/MediaScannerConnection$OnScanCompletedListener;)V",
            &[
                JValue::Object(context),
                JValue::Object(&paths),
                JValue::Object(&types),
                JValue::Object(&null),
            ],
        )?;
        Ok(())
    })();
    if let Err(fail) = scanned {
        // The file is kept; the gallery finds it at its next scan
        log::warn!(
            "Pictures: {shown} written, but the media scanner wasn't told: {}",
            fail.say(env)
        );
    }
    Ok(StoredPicture {
        path: shown,
        uri: None,
    })
}

fn put_text(env: &mut JNIEnv, values: &JObject, key: &str, value: &str) -> Result<(), Fail> {
    let key = env.new_string(key)?;
    let value = env.new_string(value)?;
    env.call_method(
        values,
        "put",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&key), JValue::Object(&value)],
    )?;
    Ok(())
}

fn put_int(env: &mut JNIEnv, values: &JObject, key: &str, value: i32) -> Result<(), Fail> {
    let key = env.new_string(key)?;
    let boxed = env
        .call_static_method(
            "java/lang/Integer",
            "valueOf",
            "(I)Ljava/lang/Integer;",
            &[JValue::Int(value)],
        )?
        .l()?;
    env.call_method(
        values,
        "put",
        "(Ljava/lang/String;Ljava/lang/Integer;)V",
        &[JValue::Object(&key), JValue::Object(&boxed)],
    )?;
    Ok(())
}

/// A Java string as Rust's; `null` as empty.
fn text(env: &mut JNIEnv, value: JObject) -> Result<String, Fail> {
    if value.is_null() {
        return Ok(String::new());
    }
    let value = JString::from(value);
    let text = env.get_string(&value)?.into();
    Ok(text)
}

/// Why a call failed: a Java exception's own words, or the JNI error's.
enum Fail {
    Jni(jni::errors::Error),
    Said(String),
}

impl From<jni::errors::Error> for Fail {
    fn from(e: jni::errors::Error) -> Self {
        Fail::Jni(e)
    }
}

impl Fail {
    /// The reason, with any pending exception cleared, so the next JNI
    /// call is allowed.
    fn say(self, env: &mut JNIEnv) -> String {
        let thrown = thrown(env);
        match self {
            Fail::Said(why) => why,
            Fail::Jni(jni::errors::Error::JavaException) => {
                thrown.unwrap_or_else(|| "a Java exception".into())
            }
            Fail::Jni(e) => thrown.map_or_else(|| e.to_string(), |t| format!("{e}: {t}")),
        }
    }
}

/// The pending exception's `toString()`, cleared; `None` with none.
fn thrown(env: &mut JNIEnv) -> Option<String> {
    if !env.exception_check().unwrap_or(false) {
        return None;
    }
    let throwable = env.exception_occurred().ok()?;
    env.exception_clear().ok()?;
    let said = env
        .call_method(&throwable, "toString", "()Ljava/lang/String;", &[])
        .and_then(|v| v.l());
    match said {
        Ok(said) => text(env, said).ok(),
        Err(_) => {
            let _ = env.exception_clear();
            Some("a Java exception".into())
        }
    }
}
