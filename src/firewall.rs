//! Will Windows Firewall let the phone in? When the app first listens, Windows asks, and its
//! dialog only ticks *Private* networks by default, so if your Wi-Fi is set to *Public* the phone
//! can't connect over Wi-Fi, and nothing tells you why. This checks for exactly that, and can
//! fix it with one admin prompt.

use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, VARIANT_TRUE, WPARAM};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE};

/// True if inbound connections to this exe are allowed on every network type the PC is
/// currently connected to (or we couldn't tell, in which case we don't nag).
pub fn allows_phone() -> bool {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = check().unwrap_or(true);
        if com.is_ok() {
            CoUninitialize();
        }
        result
    }
}

unsafe fn check() -> windows::core::Result<bool> {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL)?;

    // Which firewall profiles matter: those of the connected networks, minus any with the
    // firewall switched off.
    let mut required = connected_profiles().unwrap_or(NET_FW_PROFILE2_PRIVATE.0);
    for profile in [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC] {
        if required & profile.0 != 0 && policy.get_FirewallEnabled(profile)? != VARIANT_TRUE {
            required &= !profile.0;
        }
    }
    if required == 0 {
        return Ok(true);
    }

    // What this exe's inbound rules allow and block.
    let (mut allowed, mut blocked) = (0i32, 0i32);
    let rules: IEnumVARIANT = policy.Rules()?._NewEnum()?.cast()?;
    loop {
        let mut item = [VARIANT::default()];
        let mut fetched = 0u32;
        if rules.Next(&mut item, &mut fetched).is_err() || fetched == 0 {
            break;
        }
        let Ok(dispatch) = IDispatch::try_from(&item[0]) else { continue };
        let Ok(rule) = dispatch.cast::<INetFwRule>() else { continue };
        if rule.Enabled()? != VARIANT_TRUE || rule.Direction()? != NET_FW_RULE_DIR_IN {
            continue;
        }
        if rule.ApplicationName().map(|a| a.to_string().to_lowercase()).unwrap_or_default() != exe {
            continue;
        }
        let profiles = rule.Profiles()?;
        if rule.Action()? == NET_FW_ACTION_ALLOW {
            allowed |= profiles;
        } else {
            blocked |= profiles;
        }
    }
    Ok(allowed & required == required && blocked & required == 0)
}

/// Firewall profile bits for every connected network (Public / Private / Domain).
unsafe fn connected_profiles() -> windows::core::Result<i32> {
    let nlm: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
    let networks = nlm.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
    let mut profiles = 0;
    loop {
        let mut item = [None];
        let mut fetched = 0u32;
        if networks.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
            break;
        }
        let Some(network) = item[0].take() else { break };
        profiles |= match network.GetCategory()? {
            NLM_NETWORK_CATEGORY_PUBLIC => NET_FW_PROFILE2_PUBLIC.0,
            NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => NET_FW_PROFILE2_DOMAIN.0,
            _ => NET_FW_PROFILE2_PRIVATE.0,
        };
    }
    Ok(if profiles == 0 { NET_FW_PROFILE2_PRIVATE.0 } else { profiles })
}

/// Replaces this exe's inbound rules with one that allows it on all networks (the pairing token
/// still guards Wi-Fi uploads). Shows the Windows admin prompt. When it finishes, `notify` is
/// posted to `hwnd` so the caller can re-check.
pub fn fix(hwnd: HWND, notify: u32) {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string();
    let args = format!(
        "/c netsh advfirewall firewall delete rule name=all dir=in program=\"{exe}\" & \
         netsh advfirewall firewall add rule name=\"ClipboardSync\" dir=in action=allow program=\"{exe}\" enable=yes profile=any"
    );
    let verb = HSTRING::from("runas");
    let file = HSTRING::from("cmd.exe");
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) }.is_err() {
        return; // cancelled at the admin prompt
    }
    // Wait for netsh off the UI thread, then ask the window to re-check.
    let (process, window) = (info.hProcess.0 as isize, hwnd.0 as isize);
    std::thread::spawn(move || unsafe {
        let process = HANDLE(process as *mut _);
        if !process.is_invalid() {
            WaitForSingleObject(process, INFINITE);
            let _ = CloseHandle(process);
        }
        let _ = PostMessageW(Some(HWND(window as *mut _)), notify, WPARAM(0), LPARAM(0));
    });
}
