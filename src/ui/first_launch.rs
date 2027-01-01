use crate::crypto::{
    self, EncryptedVaultFile, GpgKeyCandidate, SshKeyCandidate, UnlockSecret,
};
use crate::models::{EncryptionMethod, VaultData};
use crate::ui::components::{
    btn_outline, btn_primary, card_header, section_heading, status_banner, ui_card,
};
use crate::ui::theme::mono_text_size;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionChoice {
    Ssh,
    Gpg,
    Ed25519Manual,
}

pub enum VaultAuthEvent {
    Unlocked {
        vault_file: EncryptedVaultFile,
        data: VaultData,
        secret: UnlockSecret,
    },
}

/// First-launch encryption setup modal/view AND vault unlock screen.
pub struct VaultGateView {
    pub is_first_launch: bool,
    pub preserve_data: Option<VaultData>,
    pub existing_header: Option<EncryptedVaultFile>,
    pub choice: EncryptionChoice,

    // SSH setup state
    pub ssh_keys: Vec<SshKeyCandidate>,
    pub selected_ssh_idx: usize,
    pub ssh_passphrase_input: Entity<InputState>,

    // GPG setup state
    pub gpg_available: bool,
    pub gpg_keys: Vec<GpgKeyCandidate>,
    pub selected_gpg_idx: usize,
    pub gpg_symmetric: bool,
    pub gpg_passphrase_input: Entity<InputState>,

    // Manual Ed25519 setup state
    pub ed25519_priv_input: Entity<InputState>,
    pub ed25519_pub_hex: String,
    pub ed25519_store_locally: bool,

    // Unlock screen input
    pub unlock_secret_input: Entity<InputState>,

    pub status_msg: Option<String>,
    pub error_msg: Option<String>,
}

impl EventEmitter<VaultAuthEvent> for VaultGateView {}

impl VaultGateView {
    pub fn new_first_launch(
        preserve_data: Option<VaultData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ssh_keys = crypto::discover_ssh_ed25519_keys();
        let gpg_available = crypto::gpg_available();
        let gpg_keys = if gpg_available {
            crypto::discover_gpg_keys()
        } else {
            Vec::new()
        };
        let (priv_hex, pub_hex) = crypto::generate_ed25519_keypair();

        let ssh_passphrase_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional passphrase for generated SSH key")
                .masked(true)
        });
        let gpg_passphrase_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("GPG passphrase (for symmetric mode)")
                .masked(true)
        });
        let ed25519_priv_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("64-char hex Ed25519 private seed")
                .default_value(priv_hex.as_str())
        });
        let unlock_secret_input = cx.new(|cx| InputState::new(window, cx).masked(true));

        let gpg_symmetric = gpg_keys.is_empty();
        Self {
            is_first_launch: true,
            preserve_data,
            existing_header: None,
            choice: EncryptionChoice::Ssh,
            ssh_keys,
            selected_ssh_idx: 0,
            ssh_passphrase_input,
            gpg_available,
            gpg_keys,
            selected_gpg_idx: 0,
            gpg_symmetric,
            gpg_passphrase_input,
            ed25519_priv_input,
            ed25519_pub_hex: pub_hex,
            ed25519_store_locally: true,
            unlock_secret_input,
            status_msg: None,
            error_msg: None,
        }
    }

    pub fn new_unlock(
        header: EncryptedVaultFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match &header.method {
            EncryptionMethod::Ssh { .. } => "Enter SSH key passphrase",
            EncryptionMethod::Gpg { .. } => "Enter GPG passphrase",
            EncryptionMethod::Ed25519Manual { .. } => "Paste 64-hex-char Ed25519 private key",
        };
        let masked = !matches!(header.method, EncryptionMethod::Ed25519Manual { .. });

        let ssh_passphrase_input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let gpg_passphrase_input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let ed25519_priv_input = cx.new(|cx| InputState::new(window, cx));
        let unlock_secret_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
        });

        Self {
            is_first_launch: false,
            preserve_data: None,
            existing_header: Some(header),
            choice: EncryptionChoice::Ssh,
            ssh_keys: Vec::new(),
            selected_ssh_idx: 0,
            ssh_passphrase_input,
            gpg_available: crypto::gpg_available(),
            gpg_keys: Vec::new(),
            selected_gpg_idx: 0,
            gpg_symmetric: false,
            gpg_passphrase_input,
            ed25519_priv_input,
            ed25519_pub_hex: String::new(),
            ed25519_store_locally: false,
            unlock_secret_input,
            status_msg: None,
            error_msg: None,
        }
    }

    fn regenerate_ed25519(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (priv_hex, pub_hex) = crypto::generate_ed25519_keypair();
        self.ed25519_pub_hex = pub_hex;
        self.ed25519_priv_input.update(cx, |state, cx| {
            state.set_value(priv_hex.as_str(), window, cx);
        });
        self.status_msg = Some("Generated fresh Ed25519 keypair.".into());
        self.error_msg = None;
        cx.notify();
    }

    fn generate_ssh_key(&mut self, cx: &mut Context<Self>) {
        let pass = self.ssh_passphrase_input.read(cx).value().to_string();
        let pass_opt = (!pass.trim().is_empty()).then_some(pass.trim());
        match crypto::generate_ssh_ed25519_key(pass_opt) {
            Ok(candidate) => {
                self.ssh_keys.insert(0, candidate);
                self.selected_ssh_idx = 0;
                self.status_msg = Some("Generated ~/.ssh/rstablegui_ed25519".into());
                self.error_msg = None;
            }
            Err(e) => {
                self.error_msg = Some(e.to_string());
            }
        }
        cx.notify();
    }

    fn create_vault(&mut self, cx: &mut Context<Self>) {
        self.error_msg = None;
        let initial_data = self.preserve_data.clone().unwrap_or_default();

        match self.choice {
            EncryptionChoice::Ssh => {
                let Some(key) = self.ssh_keys.get(self.selected_ssh_idx).cloned() else {
                    self.error_msg = Some(
                        "No Ed25519 SSH key selected. Click 'Generate SSH Ed25519 Key' first."
                            .into(),
                    );
                    cx.notify();
                    return;
                };
                let method = EncryptionMethod::Ssh {
                    public_key_path: key.public_path.to_string_lossy().to_string(),
                    private_key_path: key.private_key_path_str(),
                    key_comment: key.comment.clone(),
                };
                let pass = self.ssh_passphrase_input.read(cx).value().to_string();
                let secret = if key.is_encrypted {
                    UnlockSecret::SshPassphrase(Zeroizing::new(pass))
                } else {
                    UnlockSecret::None
                };
                match crypto::encrypt_and_save_vault(&method, &initial_data, None) {
                    Ok(()) => {
                        if let Ok(header) = crypto::read_vault_header() {
                            cx.emit(VaultAuthEvent::Unlocked {
                                vault_file: header,
                                data: initial_data,
                                secret,
                            });
                        }
                    }
                    Err(e) => self.error_msg = Some(e.to_string()),
                }
            }
            EncryptionChoice::Gpg => {
                if !self.gpg_available {
                    self.error_msg = Some("gpg binary not found in PATH.".into());
                    cx.notify();
                    return;
                }
                let pass = self.gpg_passphrase_input.read(cx).value().to_string();
                let (method, pass_opt, secret) = if self.gpg_symmetric {
                    if pass.trim().is_empty() {
                        self.error_msg =
                            Some("Enter a passphrase for GPG symmetric encryption.".into());
                        cx.notify();
                        return;
                    }
                    (
                        EncryptionMethod::Gpg {
                            recipient: "symmetric".into(),
                            fingerprint: String::new(),
                            symmetric: true,
                        },
                        Some(pass.clone()),
                        UnlockSecret::GpgPassphrase(Zeroizing::new(pass)),
                    )
                } else {
                    let Some(k) = self.gpg_keys.get(self.selected_gpg_idx) else {
                        self.error_msg = Some(
                            "No GPG secret key found. Switch to Symmetric GPG mode or create a GPG key."
                                .into(),
                        );
                        cx.notify();
                        return;
                    };
                    (
                        EncryptionMethod::Gpg {
                            recipient: k.uid.clone(),
                            fingerprint: k.fingerprint.clone(),
                            symmetric: false,
                        },
                        None,
                        UnlockSecret::None,
                    )
                };

                match crypto::encrypt_and_save_vault(&method, &initial_data, pass_opt.as_deref()) {
                    Ok(()) => {
                        if let Ok(header) = crypto::read_vault_header() {
                            cx.emit(VaultAuthEvent::Unlocked {
                                vault_file: header,
                                data: initial_data,
                                secret,
                            });
                        }
                    }
                    Err(e) => self.error_msg = Some(e.to_string()),
                }
            }
            EncryptionChoice::Ed25519Manual => {
                let priv_hex = self.ed25519_priv_input.read(cx).value().to_string();
                let pub_hex = match crypto::derive_ed25519_public_hex(&priv_hex) {
                    Ok(p) => p,
                    Err(e) => {
                        self.error_msg = Some(e.to_string());
                        cx.notify();
                        return;
                    }
                };
                self.ed25519_pub_hex = pub_hex.clone();

                if self.ed25519_store_locally {
                    if let Err(e) = crypto::save_local_ed25519_key(&priv_hex) {
                        self.error_msg = Some(e.to_string());
                        cx.notify();
                        return;
                    }
                } else {
                    crypto::remove_local_ed25519_key();
                }

                let method = EncryptionMethod::Ed25519Manual {
                    public_key_hex: pub_hex,
                    key_label: "rstablegui-ed25519".into(),
                    store_private_locally: self.ed25519_store_locally,
                };
                match crypto::encrypt_and_save_vault(&method, &initial_data, None) {
                    Ok(()) => {
                        if let Ok(header) = crypto::read_vault_header() {
                            cx.emit(VaultAuthEvent::Unlocked {
                                vault_file: header,
                                data: initial_data,
                                secret: UnlockSecret::Ed25519PrivateHex(Zeroizing::new(priv_hex)),
                            });
                        }
                    }
                    Err(e) => self.error_msg = Some(e.to_string()),
                }
            }
        }
        cx.notify();
    }

    fn attempt_unlock(&mut self, cx: &mut Context<Self>) {
        let Some(header) = self.existing_header.clone() else {
            return;
        };
        let entered = self.unlock_secret_input.read(cx).value().to_string();
        let secret = match &header.method {
            EncryptionMethod::Ssh { .. } => UnlockSecret::SshPassphrase(Zeroizing::new(entered)),
            EncryptionMethod::Gpg { .. } => UnlockSecret::GpgPassphrase(Zeroizing::new(entered)),
            EncryptionMethod::Ed25519Manual { .. } => {
                UnlockSecret::Ed25519PrivateHex(Zeroizing::new(entered))
            }
        };
        match crypto::decrypt_vault(&header, &secret) {
            Ok(data) => {
                self.error_msg = None;
                cx.emit(VaultAuthEvent::Unlocked {
                    vault_file: header,
                    data,
                    secret,
                });
            }
            Err(e) => {
                self.error_msg = Some(e.to_string());
                cx.notify();
            }
        }
    }
}

trait SshPathExt {
    fn private_key_path_str(&self) -> String;
}

impl SshPathExt for SshKeyCandidate {
    fn private_key_path_str(&self) -> String {
        self.private_path.to_string_lossy().to_string()
    }
}

impl Render for VaultGateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();

        if !self.is_first_launch {
            let method_label = self
                .existing_header
                .as_ref()
                .map(|h| h.method.short_label())
                .unwrap_or("Encrypted Vault");

            return div()
                .size_full()
                .bg(theme.background)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    ui_card(cx)
                        .w_full()
                        .max_w(px(480.))
                        .child(card_header(
                            "Unlock Encrypted Vault",
                            Some(format!("Protection: {method_label}").into()),
                            None,
                            cx,
                        ))
                        .child(
                            v_flex()
                                .p_5()
                                .gap_4()
                                .child(Input::new(&self.unlock_secret_input))
                                .when_some(self.error_msg.clone(), |this, err| {
                                    this.child(status_banner(false, err, cx))
                                })
                                .child(
                                    h_flex().justify_end().child(
                                        btn_primary("unlock-vault-btn", "Unlock Connections")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.attempt_unlock(cx);
                                            })),
                                    ),
                                ),
                        ),
                )
                .into_any_element();
        }

        // First-launch encryption choice dialog
        let card = |id: &'static str,
                    choice: EncryptionChoice,
                    title: &'static str,
                    desc: &'static str,
                    active: bool| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .p_3p5()
                .rounded_md()
                .cursor_pointer()
                .border_1()
                .border_color(if active { theme.primary } else { theme.border })
                .bg(if active {
                    theme.primary.opacity(0.12)
                } else {
                    theme.background
                })
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(theme.sidebar_accent.opacity(0.6))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choice = choice;
                    this.error_msg = None;
                    this.status_msg = None;
                    cx.notify();
                }))
                .child(
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(desc),
                        ),
                )
        };

        let method_details = match self.choice {
            EncryptionChoice::Ssh => v_flex()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Uses an OpenSSH Ed25519 keypair (X25519 ECDH + ChaCha20-Poly1305) to encrypt saved database credentials."),
                )
                .when(self.ssh_keys.is_empty(), |this| {
                    this.child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(theme.muted)
                            .text_xs()
                            .child("No Ed25519 SSH keys found in ~/.ssh/. Generate a dedicated key below."),
                    )
                })
                .when(!self.ssh_keys.is_empty(), |this| {
                    let mut list = v_flex().gap_1();
                    for (idx, k) in self.ssh_keys.iter().enumerate() {
                        let selected = idx == self.selected_ssh_idx;
                        let label = format!(
                            "{} ({}{})",
                            k.private_path.display(),
                            if k.comment.is_empty() { "ssh-ed25519" } else { &k.comment },
                            if k.is_encrypted { ", passphrase protected" } else { "" }
                        );
                        list = list.child(
                            div()
                                .id(("ssh-key-opt", idx))
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .cursor_pointer()
                                .border_1()
                                .border_color(if selected { theme.primary } else { theme.border })
                                .bg(if selected { theme.accent } else { theme.background })
                                .text_xs()
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected_ssh_idx = idx;
                                    cx.notify();
                                })),
                        );
                    }
                    this.child(list)
                })
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&self.ssh_passphrase_input)))
                        .child(
                            btn_outline("gen-ssh-key", "Generate SSH Key")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.generate_ssh_key(cx);
                                })),
                        ),
                ),

            EncryptionChoice::Gpg => v_flex()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Uses GnuPG (gpg) to encrypt the connection vault with your GPG secret key or symmetric passphrase."),
                )
                .child(
                    Checkbox::new("gpg-sym-toggle")
                        .checked(self.gpg_symmetric)
                        .label("Use GPG Symmetric Passphrase (AES256)")
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.gpg_symmetric = *checked;
                            cx.notify();
                        })),
                )
                .when(self.gpg_symmetric, |this| {
                    this.child(Input::new(&self.gpg_passphrase_input))
                })
                .when(!self.gpg_symmetric, |this| {
                    if self.gpg_keys.is_empty() {
                        this.child(
                            div()
                                .p_3()
                                .rounded_md()
                                .bg(theme.muted)
                                .text_xs()
                                .child("No GPG secret keys detected. Enable symmetric mode above or create a GPG key with `gpg --gen-key`."),
                        )
                    } else {
                        let mut list = v_flex().gap_1();
                        for (idx, k) in self.gpg_keys.iter().enumerate() {
                            let selected = idx == self.selected_gpg_idx;
                            list = list.child(
                                div()
                                    .id(("gpg-key-opt", idx))
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if selected { theme.primary } else { theme.border })
                                    .bg(if selected { theme.accent } else { theme.background })
                                    .text_xs()
                                    .child(format!("{} [{}]", k.uid, &k.fingerprint[..k.fingerprint.len().min(16)]))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_gpg_idx = idx;
                                        cx.notify();
                                    })),
                            );
                        }
                        this.child(list)
                    }
                }),

            EncryptionChoice::Ed25519Manual => v_flex()
                .gap_3()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Manual Ed25519 key encryption (X25519 ECDH + HKDF-SHA256 + ChaCha20-Poly1305). Save your private seed safely!"),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&self.ed25519_priv_input)))
                        .child(
                            btn_outline("regen-ed25519", "Regenerate")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.regenerate_ed25519(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .bg(theme.muted)
                        .text_size(mono_text_size(&theme))
                        .font_family(theme.mono_font_family.clone())
                        .truncate()
                        .child(format!("Public Key (hex): {}", self.ed25519_pub_hex)),
                )
                .child(
                    Checkbox::new("ed25519-store-local")
                        .checked(self.ed25519_store_locally)
                        .label("Store private key locally in 0600 keyfile (uncheck to require key on every launch)")
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.ed25519_store_locally = *checked;
                            cx.notify();
                        })),
                ),
        };

        div()
            .size_full()
            .bg(theme.background)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                ui_card(cx)
                    .w_full()
                    .max_w(px(780.))
                    .overflow_hidden()
                    .p_6()
                    .gap_4()
                    .child(section_heading(
                        "Welcome to rstablegui — Setup Vault Encryption",
                        "All saved database hosts, usernames, and passwords are stored encrypted on disk. Choose how to protect your vault:",
                        cx,
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .items_stretch()
                            .child(card(
                                "choice-ssh",
                                EncryptionChoice::Ssh,
                                "SSH Key",
                                "OpenSSH Ed25519 keypair",
                                self.choice == EncryptionChoice::Ssh,
                            ))
                            .child(card(
                                "choice-gpg",
                                EncryptionChoice::Gpg,
                                "GPG",
                                "GnuPG key or AES passphrase",
                                self.choice == EncryptionChoice::Gpg,
                            ))
                            .child(card(
                                "choice-ed25519",
                                EncryptionChoice::Ed25519Manual,
                                "Manual Ed25519",
                                "Raw Ed25519 keypair encryption",
                                self.choice == EncryptionChoice::Ed25519Manual,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p_4()
                            .rounded_md()
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .child(method_details),
                    )
                    .when_some(self.status_msg.clone(), |this, msg| {
                        this.child(status_banner(true, msg, cx))
                    })
                    .when_some(self.error_msg.clone(), |this, err| {
                        this.child(status_banner(false, err, cx))
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("Vault file: {}", crypto::vault_path().display())),
                            )
                            .child(
                                btn_primary("create-encrypted-vault", "Initialize Encrypted Vault")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_vault(cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
