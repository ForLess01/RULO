//! What a phone needs to reach this computer with `rulo mirror`, checked step by step.

use rulo_core::ipc::MirrorView;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Where an SSH shell finds `rulo`, whatever its `PATH` says.
const REMOTE_RULO: &str = "~/.local/bin/rulo";

/// The "Connect phone" sheet.
#[derive(Debug, Clone, Default)]
pub struct PhoneSetup {
    /// `None` while the checks run.
    pub checks: Option<Checks>,
    /// Why the last action did not work.
    pub error: Option<String>,
    pub copied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checks {
    pub ssh: bool,
    pub tailscale: Option<Ipv4Addr>,
    /// Name of this computer in its own network.
    pub local_name: String,
    pub user: String,
    pub link: bool,
    pub key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneAction {
    OpenSharing,
    GetTailscale,
    CreateLink,
    CopyCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Done,
    /// It works, with a limit worth knowing.
    Limited,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub title: &'static str,
    pub detail: String,
    pub state: StepState,
    pub action: Option<(&'static str, PhoneAction)>,
}

impl Checks {
    /// Looks at this computer. It can take a moment: call it off the UI thread.
    pub fn run(home: &Path) -> Self {
        Self {
            ssh: TcpStream::connect_timeout(
                &SocketAddr::from((Ipv4Addr::LOCALHOST, 22)),
                Duration::from_millis(400),
            )
            .is_ok(),
            tailscale: tailscale_address(),
            local_name: local_name(),
            user: std::env::var("USER").unwrap_or_default(),
            link: link_path(home).exists(),
            // Only its size: what it says is none of RULO's business.
            key: fs::metadata(home.join(".ssh/authorized_keys")).is_ok_and(|m| m.len() > 0),
        }
    }

    pub fn host(&self) -> String {
        match self.tailscale {
            Some(ip) => ip.to_string(),
            None => self.local_name.clone(),
        }
    }

    pub fn command(&self) -> String {
        let target = format!("{}@{}", self.user, self.host());
        let plain = |c: char| c.is_ascii_alphanumeric() || "@.-_".contains(c);
        let target = if target.chars().all(plain) {
            target
        } else {
            format!("'{}'", target.replace('\'', r"'\''"))
        };
        format!("ssh -t {target} '{REMOTE_RULO} mirror'")
    }

    pub fn steps(&self, mirrors: &[MirrorView]) -> [Step; 5] {
        let done = |ok: bool| {
            if ok {
                StepState::Done
            } else {
                StepState::Missing
            }
        };
        let mac = cfg!(target_os = "macos");
        [
            Step {
                title: rulo_core::tr("Allow SSH", "Permitir SSH"),
                detail: match (self.ssh, mac) {
                    (true, _) => rulo_core::tr(
                        "This computer accepts SSH connections",
                        "Este equipo acepta conexiones SSH",
                    )
                    .into(),
                    (false, true) => rulo_core::tr(
                        "Turn on Remote Login, only for your user",
                        "Activa Inicio de sesión remoto, solo para tu usuario",
                    )
                    .into(),
                    (false, false) => rulo_core::tr(
                        "Start the SSH server (sshd)",
                        "Inicia el servidor SSH (sshd)",
                    )
                    .into(),
                },
                state: done(self.ssh),
                action: (!self.ssh && mac).then_some((
                    rulo_core::tr("Open Settings", "Abrir Ajustes"),
                    PhoneAction::OpenSharing,
                )),
            },
            Step {
                title: rulo_core::tr("Make it reachable", "Hacerlo accesible"),
                detail: match self.tailscale {
                    Some(ip) => {
                        if rulo_core::is_es() {
                            format!("Desde cualquier lugar, con Tailscale: {ip}")
                        } else {
                            format!("From anywhere, with Tailscale: {ip}")
                        }
                    }
                    None => {
                        if rulo_core::is_es() {
                            format!("Solo desde esta red: {}", self.local_name)
                        } else {
                            format!("Only from this network: {}", self.local_name)
                        }
                    }
                },
                state: match self.tailscale {
                    Some(_) => StepState::Done,
                    None => StepState::Limited,
                },
                action: self.tailscale.is_none().then_some((
                    rulo_core::tr("Get Tailscale", "Obtener Tailscale"),
                    PhoneAction::GetTailscale,
                )),
            },
            Step {
                title: rulo_core::tr(
                    "Put rulo where SSH finds it",
                    "Colocar rulo donde SSH lo encuentre",
                ),
                detail: if self.link {
                    REMOTE_RULO.into()
                } else if rulo_core::is_es() {
                    format!("Un enlace a esta app en {REMOTE_RULO}")
                } else {
                    format!("A link to this app at {REMOTE_RULO}")
                },
                state: done(self.link),
                action: (!self.link).then_some((
                    rulo_core::tr("Create link", "Crear enlace"),
                    PhoneAction::CreateLink,
                )),
            },
            Step {
                title: rulo_core::tr(
                    "Authorize the phone's key",
                    "Autorizar la clave del teléfono",
                ),
                detail: if self.key {
                    rulo_core::tr(
                        "~/.ssh/authorized_keys has keys; the phone's must be one",
                        "~/.ssh/authorized_keys tiene claves; la del teléfono debe estar ahí",
                    )
                    .into()
                } else {
                    rulo_core::tr(
                        "Add its public key to ~/.ssh/authorized_keys",
                        "Agrega su clave pública a ~/.ssh/authorized_keys",
                    )
                    .into()
                },
                // Whose keys they are is only known once a device gets in.
                state: match (self.key, mirrors.is_empty()) {
                    (false, _) => StepState::Missing,
                    (true, true) => StepState::Limited,
                    (true, false) => StepState::Done,
                },
                action: None,
            },
            Step {
                title: rulo_core::tr("Connect", "Conectar"),
                detail: match mirrors.iter().rfind(|m| !m.name.is_empty()) {
                    Some(m) => {
                        if rulo_core::is_es() {
                            format!("{} está conectado", m.name)
                        } else {
                            format!("{} is connected", m.name)
                        }
                    }
                    None => {
                        if rulo_core::is_es() {
                            format!(
                                "Host {}, usuario {}, luego ejecuta el comando de abajo",
                                self.host(),
                                self.user
                            )
                        } else {
                            format!(
                                "Host {}, user {}, then run the command below",
                                self.host(),
                                self.user
                            )
                        }
                    }
                },
                state: done(!mirrors.is_empty()),
                action: None,
            },
        ]
    }
}

fn link_path(home: &Path) -> PathBuf {
    home.join(".local/bin/rulo")
}

/// Links `exe` where SSH shells look for it. Replaces a link that leads nowhere, never a file.
pub fn create_link(home: &Path, exe: &Path) -> Result<(), String> {
    if exe
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Err(rulo_core::tr(
            "Move RULO to Applications and open it again",
            "Mueve RULO a Aplicaciones y ábrelo de nuevo",
        )
        .into());
    }
    let link = link_path(home);
    if link.exists() {
        return Ok(());
    }
    let create = || -> std::io::Result<()> {
        if let Some(dir) = link.parent() {
            fs::create_dir_all(dir)?;
        }
        if link.is_symlink() {
            fs::remove_file(&link)?;
        }
        #[cfg(unix)]
        return std::os::unix::fs::symlink(exe, &link);
        #[cfg(not(unix))]
        return Err(std::io::Error::other(format!("no mirror for {exe:?} here")));
    };
    create().map_err(|e| {
        if rulo_core::is_es() {
            format!("No se pudo crear el enlace: {e}")
        } else {
            format!("Could not create the link: {e}")
        }
    })
}

/// Address of this computer in its Tailscale network. Asks the system which address it would
/// use to reach Tailscale's own resolver; connecting a UDP socket sends nothing.
fn tailscale_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((Ipv4Addr::new(100, 100, 100, 100), 53))
        .ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_tailscale(ip) => Some(ip),
        _ => None,
    }
}

/// 100.64.0.0/10, the range Tailscale assigns.
fn is_tailscale(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

fn local_name() -> String {
    let output = |cmd: &str, args: &[&str]| {
        let out = Command::new(cmd).args(args).output().ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !name.is_empty()).then_some(name)
    };
    let name = if cfg!(target_os = "macos") {
        output("/usr/sbin/scutil", &["--get", "LocalHostName"])
    } else {
        output("hostname", &[])
    };
    match name {
        Some(name) if name.contains('.') => name,
        Some(name) => format!("{name}.local"),
        None => "localhost".into(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn ready() -> Checks {
        Checks {
            ssh: true,
            tailscale: Some(Ipv4Addr::new(100, 64, 0, 1)),
            local_name: "studio.local".into(),
            user: "demo".into(),
            link: true,
            key: true,
        }
    }

    #[test]
    fn the_command_works_as_it_is_pasted() {
        let mut checks = ready();
        assert_eq!(
            checks.command(),
            "ssh -t demo@100.64.0.1 '~/.local/bin/rulo mirror'"
        );
        checks.tailscale = None;
        assert_eq!(
            checks.command(),
            "ssh -t demo@studio.local '~/.local/bin/rulo mirror'"
        );
        checks.user = "de mo; rm".into();
        assert!(
            checks
                .command()
                .starts_with("ssh -t 'de mo; rm@studio.local' ")
        );
    }

    #[test]
    fn each_missing_step_says_what_to_do() {
        let states = |c: &Checks| c.steps(&[]).map(|s| s.state);
        use StepState::*;
        assert_eq!(states(&ready()), [Done, Done, Done, Limited, Missing]);
        let nothing = Checks {
            ssh: false,
            tailscale: None,
            link: false,
            key: false,
            ..ready()
        };
        assert_eq!(
            states(&nothing),
            [Missing, Limited, Missing, Missing, Missing]
        );
        let steps = nothing.steps(&[]);
        assert_eq!(
            steps[2].action,
            Some(("Create link", PhoneAction::CreateLink))
        );
        assert!(steps[1].detail.contains("studio.local"));

        let phone = MirrorView {
            name: "Moshi · 100.64.0.3".into(),
            ..Default::default()
        };
        let steps = ready().steps(&[phone]);
        assert!(steps.iter().all(|s| s.state == Done));
        let connected = &steps[4];
        assert_eq!(connected.detail, "Moshi · 100.64.0.3 is connected");
    }

    #[test]
    fn only_tailscales_range_counts() {
        assert!(is_tailscale(Ipv4Addr::new(100, 101, 2, 3)));
        assert!(!is_tailscale(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(!is_tailscale(Ipv4Addr::new(192, 168, 1, 20)));
    }

    #[cfg(unix)]
    #[test]
    fn the_link_replaces_a_dead_one_but_never_a_file() {
        let home = std::env::temp_dir().join(format!("rulo-link-test-{}", std::process::id()));
        let exe = home.join("RULO.app/rulo");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "app").unwrap();
        create_link(&home, &exe).unwrap();
        assert_eq!(fs::read_link(link_path(&home)).unwrap(), exe);

        fs::remove_file(link_path(&home)).unwrap();
        std::os::unix::fs::symlink(home.join("gone"), link_path(&home)).unwrap();
        create_link(&home, &exe).unwrap();
        assert_eq!(fs::read_link(link_path(&home)).unwrap(), exe);

        fs::remove_file(link_path(&home)).unwrap();
        fs::write(link_path(&home), "mine").unwrap();
        create_link(&home, &exe).unwrap();
        assert_eq!(fs::read_to_string(link_path(&home)).unwrap(), "mine");

        let moved = Path::new("/private/var/folders/x/AppTranslocation/y/rulo");
        assert!(create_link(&home, moved).is_err());
        let _ = fs::remove_dir_all(&home);
    }
}
