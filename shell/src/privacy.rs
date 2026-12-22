// SPDX-License-Identifier: GPL-3.0-or-later
use cef::{CefString, CommandLine, ImplCommandLine, ImplPreferenceManager, ImplValue, PreferenceManager};

pub const BLOCKLIST: &str = include_str!("../service-hosts.txt");

pub fn apply(command: &CommandLine) {
    for switch in [
        "disable-background-networking", "disable-component-update", "disable-sync",
        "disable-variations", "disable-domain-reliability", "disable-breakpad",
        "disable-crash-reporter", "disable-client-side-phishing-detection",
        "disable-field-trial-config", "safebrowsing-disable-auto-update",
        "disable-translate", "no-proxy-server", "no-pings", "site-per-process", "disable-setuid-sandbox",
        // Website logins come to Browsella's own card (asks::sign_in).
        "disable-chrome-login-prompt",
    ] {
        command.append_switch(Some(&CefString::from(switch)));
    }
    command.append_switch_with_value(
        Some(&"disable-features".into()),
        // FedCm: Chromium's own "Sign in with Google" dialog needs a Chrome tab, which CEF views lack: it crashed the
        // browser (Reddit). Without it sites use their ordinary sign-in window.
        Some(&"AimEnabled,NetworkTimeServiceQuerying,PreconnectToSearch,AutofillServerCommunication,GlicActor,GlicActorUi,FedCm".into()),
    );
    // Global Privacy Control: Chromium's own implementation sends `Sec-GPC: 1`
    // and exposes `navigator.globalPrivacyControl`. `GlobalPrivacyControlForce`
    // turns it on without the user setting that CEF has no UI for.
    command.append_switch_with_value(Some(&"enable-features".into()), Some(&"GlobalPrivacyControl,GlobalPrivacyControlForce".into()));
    let rules = BLOCKLIST.lines().map(str::trim)
        .filter(|host| !host.is_empty() && !host.starts_with('#'))
        .map(|host| format!("MAP {host} ~NOTFOUND"))
        .collect::<Vec<_>>()
        .join(",");
    command.append_switch_with_value(Some(&"host-resolver-rules".into()), Some(&rules.as_str().into()));
}

pub fn apply_preferences(preferences: &PreferenceManager) {
    for key in ["safebrowsing.enabled", "safebrowsing.enhanced", "search.suggest_enabled",
                "translate.enabled", "credentials_enable_service", "autofill.profile_enabled",
                "autofill.credit_card_enabled",
                // Chromium's own download bubble opened over the first tab and
                // took the keyboard; Browsella has its Downloads card.
                "download_bubble.partial_view_enabled"] {
        set(preferences, key, |value| value.set_bool(0));
    }
    // Block third-party cookies (1 = kBlockThirdParty) like Helium's default.
    set(preferences, "profile.cookie_controls_mode", |value| value.set_int(1));
    // Browsella restores its own tabs (browsella-session.json). Chromium's
    // restore (1 = last session) reopened native "… - Chromium" windows with
    // a foreign WM_CLASS after any unclean exit; 5 = no startup pages.
    set(preferences, "session.restore_on_startup", |value| value.set_int(5));
    // WebRTC uses only the default public interface: calls work, local IPs stay hidden.
    set(preferences, "webrtc.ip_handling_policy", |value| value.set_string(Some(&"default_public_interface_only".into())));
}

pub fn set(preferences: &PreferenceManager, key: &str, fill: impl FnOnce(&mut cef::Value) -> i32) {
    let name = CefString::from(key);
    if preferences.can_set_preference(Some(&name)) == 0 {
        eprintln!("Cannot set {key}");
        return;
    }
    if let Some(mut value) = cef::value_create() {
        fill(&mut value);
        let mut error = CefString::from(" ");
        if preferences.set_preference(Some(&name), Some(&mut value), Some(&mut error)) == 0 {
            eprintln!("Could not set {key}: {}", error.to_string());
        }
    }
}
