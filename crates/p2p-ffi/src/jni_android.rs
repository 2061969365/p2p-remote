//! Android JNI bridge matching `com.p2premote.app.P2pNative`.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::ptr;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;

use crate::{
    p2p_attach_tun_fd, p2p_create, p2p_destroy, p2p_fs_delete, p2p_fs_download, p2p_fs_list,
    p2p_fs_mkdir, p2p_fs_rename, p2p_fs_upload, p2p_power_action, p2p_start, p2p_status_json,
    p2p_stop, p2p_string_free, p2p_version, P2pErrorCode, P2pHandle,
};

fn jstring_to_cstring(env: &mut JNIEnv, input: &JString) -> Option<CString> {
    let java_str = env.get_string(input).ok()?;
    let rust_str: String = java_str.into();
    CString::new(rust_str).ok()
}

fn c_out_to_jstring(env: &mut JNIEnv, out_ptr: *mut c_char) -> jstring {
    if out_ptr.is_null() {
        return env
            .new_string("")
            .map(|s| s.into_raw())
            .unwrap_or(ptr::null_mut());
    }
    let text = unsafe {
        let s = CStr::from_ptr(out_ptr).to_string_lossy().into_owned();
        p2p_string_free(out_ptr);
        s
    };
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

fn error_json_jstring(env: &mut JNIEnv, code: P2pErrorCode) -> jstring {
    let msg = format!(r#"{{"ok":false,"error_code":{}}}"#, code as i32);
    env.new_string(msg)
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeVersion(
    env: JNIEnv,
    _class: JClass,
) -> jstring {
    let ver = unsafe { CStr::from_ptr(p2p_version()).to_string_lossy().into_owned() };
    env.new_string(ver)
        .map(|s| s.into_raw())
        .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeCreate(
    mut env: JNIEnv,
    _class: JClass,
    config_json: JString,
) -> jlong {
    let Some(c_json) = jstring_to_cstring(&mut env, &config_json) else {
        return 0;
    };
    let mut handle: *mut P2pHandle = ptr::null_mut();
    let code = unsafe { p2p_create(c_json.as_ptr(), &mut handle) };
    if code == P2pErrorCode::Ok {
        handle as jlong
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeStart(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    unsafe { p2p_start(handle as *mut P2pHandle) as jint }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeStop(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jint {
    unsafe { p2p_stop(handle as *mut P2pHandle) as jint }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    unsafe { p2p_destroy(handle as *mut P2pHandle) };
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeStatusJson(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    let mut out: *mut c_char = ptr::null_mut();
    let code = unsafe { p2p_status_json(handle as *mut P2pHandle, &mut out) };
    if code == P2pErrorCode::Ok {
        c_out_to_jstring(&mut env, out)
    } else {
        error_json_jstring(&mut env, code)
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsList(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jstring {
    let Some(c_path) = jstring_to_cstring(&mut env, &path) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let mut out: *mut c_char = ptr::null_mut();
    let code = unsafe { p2p_fs_list(handle as *mut P2pHandle, c_path.as_ptr(), &mut out) };
    if code == P2pErrorCode::Ok {
        c_out_to_jstring(&mut env, out)
    } else {
        error_json_jstring(&mut env, code)
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsUpload(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    local_path: JString,
    remote_path: JString,
) -> jstring {
    let Some(c_local) = jstring_to_cstring(&mut env, &local_path) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let Some(c_remote) = jstring_to_cstring(&mut env, &remote_path) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let mut out: *mut c_char = ptr::null_mut();
    let code = unsafe {
        p2p_fs_upload(
            handle as *mut P2pHandle,
            c_local.as_ptr(),
            c_remote.as_ptr(),
            &mut out,
        )
    };
    if code == P2pErrorCode::Ok {
        c_out_to_jstring(&mut env, out)
    } else {
        error_json_jstring(&mut env, code)
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsDownload(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    remote_path: JString,
    local_path: JString,
) -> jstring {
    let Some(c_remote) = jstring_to_cstring(&mut env, &remote_path) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let Some(c_local) = jstring_to_cstring(&mut env, &local_path) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let mut out: *mut c_char = ptr::null_mut();
    let code = unsafe {
        p2p_fs_download(
            handle as *mut P2pHandle,
            c_remote.as_ptr(),
            c_local.as_ptr(),
            &mut out,
        )
    };
    if code == P2pErrorCode::Ok {
        c_out_to_jstring(&mut env, out)
    } else {
        error_json_jstring(&mut env, code)
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsMkdir(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
) -> jint {
    let Some(c_path) = jstring_to_cstring(&mut env, &path) else {
        return P2pErrorCode::InvalidUtf8 as jint;
    };
    unsafe { p2p_fs_mkdir(handle as *mut P2pHandle, c_path.as_ptr()) as jint }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsRename(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    from: JString,
    to: JString,
) -> jint {
    let Some(c_from) = jstring_to_cstring(&mut env, &from) else {
        return P2pErrorCode::InvalidUtf8 as jint;
    };
    let Some(c_to) = jstring_to_cstring(&mut env, &to) else {
        return P2pErrorCode::InvalidUtf8 as jint;
    };
    unsafe { p2p_fs_rename(handle as *mut P2pHandle, c_from.as_ptr(), c_to.as_ptr()) as jint }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeFsDelete(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    path: JString,
    recursive: jboolean,
) -> jint {
    let Some(c_path) = jstring_to_cstring(&mut env, &path) else {
        return P2pErrorCode::InvalidUtf8 as jint;
    };
    unsafe { p2p_fs_delete(handle as *mut P2pHandle, c_path.as_ptr(), recursive != 0) as jint }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativePowerAction(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    action: JString,
    delay_secs: jint,
    confirm_token: JString,
) -> jstring {
    let Some(c_action) = jstring_to_cstring(&mut env, &action) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let Some(c_token) = jstring_to_cstring(&mut env, &confirm_token) else {
        return error_json_jstring(&mut env, P2pErrorCode::InvalidUtf8);
    };
    let mut out: *mut c_char = ptr::null_mut();
    let code = unsafe {
        p2p_power_action(
            handle as *mut P2pHandle,
            c_action.as_ptr(),
            delay_secs.max(0) as u32,
            c_token.as_ptr(),
            &mut out,
        )
    };
    if code == P2pErrorCode::Ok {
        c_out_to_jstring(&mut env, out)
    } else {
        error_json_jstring(&mut env, code)
    }
}

#[no_mangle]
pub extern "system" fn Java_com_p2premote_app_P2pNative_nativeAttachTunFd(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
    fd: jint,
    mtu: jint,
) -> jint {
    let mtu_u16 = if (576..=u16::MAX as i32).contains(&mtu) {
        mtu as u16
    } else {
        return P2pErrorCode::InvalidArgument as jint;
    };
    unsafe { p2p_attach_tun_fd(handle as *mut P2pHandle, fd, mtu_u16) as jint }
}
