# Phénix — sessions VM isolées

Gestionnaire de machines virtuelles locales persistantes (Linux / Windows) orienté bac à sable :
clones qcow2 jetables, coupe-circuit Internet à chaud, LAN bloqué par défaut.

Stack : Tauri v2 (Rust) · React + TypeScript + Tailwind v4 · QEMU (KVM / WHPX, repli TCG).

## Lancer

Prérequis : Rust, Node.js, [QEMU](https://www.qemu.org/download/) (sous Windows : activer
« Plateforme de l'hyperviseur Windows » pour WHPX).

```bash
npm install
npm run tauri dev      # développement
npm run tauri build    # installeur
cd src-tauri && cargo test   # tests (ISO, DHCP/DNS, politique réseau, pile réseau de bout en bout)
```

Données : `%APPDATA%\com.phenix.vm\` (Windows) ou `~/.local/share/com.phenix.vm/` (Linux) —
`sessions.json`, `settings.json`, `bases.json`, `base/`, `sessions/`, `downloads/`, `tmp/`.

## Arborescence

```
src-tauri/src/
  lib.rs        point d'entrée Tauri, enregistrement des commandes, arrêt ACPI à la fermeture
  commands.rs   commandes appelées par le frontend
  models.rs     Session, Settings, BaseImage, HostInfo…
  store.rs      persistance JSON (écriture atomique), chemins, catalogue d'images
  state.rs      état partagé, journal QMP, budget RAM
  host.rs       détection QEMU / qemu-img, sonde KVM / WHPX, RAM & CPU
  qmp.rs        client QMP asynchrone (set_link, system_powerdown, stop/cont, CD-ROM…)
  vm.rs         cycle de vie : clone CoW, lancement, coupe-circuit, arrêt, reset, suppression, injection
  images.rs     préparation des images mères (cloud-init Linux, autounattend Windows)
  iso.rs        écriture d'ISO 9660 + Joliet (injection, seed cloud-init, autounattend)
  net/          pile réseau filtrante du mode internet_only (smoltcp) : DHCP, DNS, relais TCP
src/
  App.tsx       données + événements temps réel, navigation, notifications
  pages/        Sessions, Images de base, Paramètres
  components/   carte de session, dialogues, barre latérale, composants UI
  lib/          types, appels au backend, formatage
```

## Installation et premier lancement

- QEMU est **fourni avec Phénix** : `scripts/preparer-qemu.ps1` (appelé par `Lancer-Phenix.bat` et `Creer-Installateur.bat`) copie la version x86_64 de QEMU dans `src-tauri/resources/qemu`, qui est intégrée à l'installateur et utilisée en priorité. Si QEMU n'est pas encore sur la machine de build, le script l'installe une fois via winget (demande Windows à accepter). QEMU est sous licence GPLv2 ; ses fichiers de licence sont inclus.
- `npx tauri build` produit un installateur NSIS (`src-tauri/target/release/bundle/nsis/`) : choix du dossier d'installation, installation pour l'utilisateur ou pour toute la machine, raccourcis.
- Au premier lancement, un assistant demande : le disque/dossier de stockage des VM (images, disques, téléchargements), le lancement au démarrage de Windows, la réduction dans la zone de notification, puis propose d'installer QEMU (winget) et d'activer WHPX (élévation administrateur). Il peut être relancé depuis Paramètres.
- Chaque nouvelle session peut aussi être placée sur un autre disque que le dossier par défaut (sélecteur de disque avec espace libre).

## Affichage des VM

Par défaut, l'écran de la VM s'affiche **dans Phénix** (onglet « Consoles ») : QEMU expose un VNC local (127.0.0.1, mot de passe aléatoire par démarrage) relayé en WebSocket et affiché avec noVNC. Barre d'outils : coupure Internet, Ctrl+Alt+Suppr, injection de fichiers, pause, arrêt, ajustement, plein écran, détacher dans une fenêtre séparée. Les modes fenêtre QEMU (GTK/SDL) restent disponibles dans Paramètres.

## Images ISO

- Linux (Ubuntu 24.04, Debian 13) : téléchargement des images cloud officielles + vérification de somme de contrôle, préparation automatique.
- Windows 11 Évaluation : l'ISO est récupérée automatiquement depuis la page publique Microsoft Evaluation Center dans la langue choisie, puis installée sans intervention.
- Windows 11 Pro / Famille : Microsoft n'autorise pas la redistribution et ne fournit pas de lien direct documenté : coller un lien de téléchargement ou choisir un fichier ISO ; l'installation est ensuite automatique.

## Réseau : comment l'isolement est garanti

| Mode | QEMU | Effet |
|---|---|---|
| `offline` | `-nic none` | aucune carte réseau |
| `internet_only` | `-netdev stream` → pile Phénix | Internet oui ; LAN, box, PC hôte et plages réservées refusés |
| `lan_approved` | `-netdev user` (NAT slirp) | accès complet, approuvé explicitement |

`restrict=on` (slirp) n'est **pas** utilisé pour `internet_only` : cette option coupe *tout* le trafic
sortant, Internet compris. La pile de Phénix filtre chaque connexion par adresse IP de destination
(IPv4 publique uniquement, adresses de l'hôte exclues), sert DHCP et un DNS filtré, et abandonne
l'UDP hors DNS et l'IPv6.

Coupe-circuit : la pile coupe toutes les connexions et refuse les nouvelles, puis QMP `set_link net0 off`
déconnecte la carte réseau. Au démarrage, la VM est lancée en pause (`-S`) pour appliquer l'état du
coupe-circuit avant que l'invité ne s'exécute.

## Limites connues

- `internet_only` : TCP + DNS uniquement (pas de ping, ni d'UDP/QUIC, ni d'IPv6).
- Si Phénix est fermé sans arrêter les VM, une VM `internet_only` reprise au redémarrage a son réseau
  coupé (la pile a disparu) : redémarrez la session pour le rétablir.
- QMP est en TCP sur 127.0.0.1. En mode `lan_approved` (VM jugée de confiance), l'invité pourrait
  l'atteindre via la passerelle slirp : n'approuvez le LAN que pour une VM sûre.
- Windows : l'ISO n'est pas fournie (licence Microsoft) ; collez le lien direct de la page Microsoft
  ou choisissez une ISO téléchargée. La langue de l'ISO doit correspondre au paramètre « Langue Windows ».

## Suivi des préparations

L'écran de la VM qui prépare une image s'ouvre dans l'onglet **Consoles** (« Installation · … ») : VNC local à mot de passe aléatoire, reconnexion automatique à chaque redémarrage de l'invité, fermeture automatique de l'onglet à la fin. La carte de l'image affiche aussi une miniature rafraîchie toutes les ~4 s. Aucune fenêtre QEMU séparée.
