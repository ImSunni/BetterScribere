<p align="center">
  <img src="icons/128x128@2x.png" width="96" alt="BetterScribere">
</p>

<h1 align="center">BetterScribere</h1>

<p align="center">
  Assistant d'appel pour Windows : transcription en direct, détection des questions<br>
  et réponses suggérées par une IA locale, pendant vos réunions Teams.
</p>

<p align="center">
  <img alt="Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-Tauri%202-B7410E">
  <img alt="IA locale" src="https://img.shields.io/badge/IA-Ollama%20(local)-222">
  <img alt="Version" src="https://img.shields.io/badge/version-1.0.0-2ea44f">
</p>

---

## Ce que fait l'appli

- **Écoute les deux côtés de l'appel** : votre micro et le son du PC (Teams, Zoom, Meet…), sans câble ni micro virtuel.
- **Transcrit en direct** avec [Deepgram](https://deepgram.com) (modèle Nova-3, français), en distinguant « Moi » et « Interlocuteur ».
- **Repère les questions** qu'on vous pose et les reformule clairement.
- **Propose une réponse** en quelques secondes, rédigée par une IA qui tourne **sur votre PC** (Ollama), à partir de vos propres fichiers (cours, notes, PDF, Word, code) ou de ses connaissances.
- **Économise vos crédits Deepgram** : rien n'est envoyé tant que vous n'avez pas cliqué sur *Commencer*, et les silences ne sont pas transmis.

## Points forts

| | |
|---|---|
| ⚡ **Léger** | Un exécutable d'environ 10 Mo écrit en Rust, démarrage instantané. |
| 🧠 **IA adaptée à chaque PC** | L'appli lit la mémoire de la carte graphique (NVIDIA, AMD, Intel) et choisit le modèle qui tient dedans. |
| 📦 **Rien à installer à la main** | Ollama (version portable) et le modèle sont téléchargés automatiquement au premier lancement. |
| 🔒 **Vos fichiers restent chez vous** | Les réponses sont générées en local. Seul l'audio part vers Deepgram pour la transcription. |
| 🪟 **Vraie fenêtre Windows 11** | Angles arrondis, ombre, animations natives, ancrage aux bords, mode compact et « toujours devant ». |
| 🔁 **Robuste** | Reconnexion automatique à Deepgram en cas de coupure réseau. |

### Modèle choisi selon la carte graphique

| Mémoire vidéo | Modèle |
|---|---|
| 10 Go et plus | Mistral Nemo 12B |
| 6,5 Go et plus | Qwen3 8B |
| 4 Go et plus | Qwen3 4B |
| Moins, ou pas de carte graphique | Qwen3 1.7B |

Le choix se change à tout moment dans **Paramètres → Réponses**.

## Installation

### Avec l'installateur

1. Téléchargez `BetterScribere_1.0.0_x64-setup.exe` depuis la page [Releases](../../releases).
2. Lancez-le : aucun droit administrateur n'est demandé.
3. Au premier lancement, l'appli vous guide :
   - création d'un compte Deepgram gratuit et ajout de la clé API ;
   - téléchargement d'Ollama et du modèle d'IA (de 1 à 7 Go selon votre carte graphique).

### Depuis le code source

Prérequis (une seule fois) :

1. [Build Tools for Visual Studio](https://visualstudio.microsoft.com/fr/visual-cpp-build-tools/), avec « Développement Desktop en C++ ».
2. [Rust](https://rustup.rs) (choix par défaut).

Lancer l'appli :

```powershell
git clone <url-de-ce-depot>
cd BetterScribere
cargo run --release
```

Fabriquer l'installateur :

```powershell
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

Le fichier est créé dans `target\release\bundle\nsis\`. Il installe l'appli pour l'utilisateur courant, ajoute un raccourci dans le menu Démarrer, installe WebView2 s'il manque, et embarque la bibliothèque C de Windows.

## Utilisation

1. Choisissez votre micro et la sortie audio dans **Paramètres → Audio** (par défaut, ceux de Windows).
2. Ajoutez vos dossiers de cours ou de notes dans **Paramètres → Mes fichiers**.
3. Cliquez sur **Commencer** au début de l'appel, **Pause** quand vous n'en avez plus besoin.

| Raccourci | Action |
|---|---|
| `Ctrl + P` | Commencer / Pause |
| `Ctrl + M` | Mode compact |
| `Ctrl + T` | Afficher la transcription |
| `Ctrl + Shift + C` | Copier la dernière réponse |

## Confidentialité

- La clé Deepgram est stockée uniquement sur votre PC, dans `%APPDATA%\BetterScribere\settings.json`. Elle n'est jamais dans ce dépôt.
- L'audio est envoyé à Deepgram seulement pendant l'écoute, et sans les silences.
- Les questions, les réponses et vos fichiers sont traités par l'IA locale et ne quittent pas votre PC.

> Pensez à prévenir les personnes avec qui vous êtes en appel que la conversation est transcrite.

## Organisation du code

| Fichier | Rôle |
|---|---|
| `src/audio.rs` | Capture du micro et du son du PC (WASAPI loopback) |
| `src/dsp.rs` | Mono, gain automatique, porte de silence |
| `src/deepgram.rs` | Transcription en streaming, KeepAlive, reconnexion |
| `src/transcript.rs` | Assemblage de la transcription |
| `src/questions.rs` | Détection et reformulation des questions |
| `src/answers.rs` | Réponses suggérées (vos fichiers, IA, ou les deux) |
| `src/context.rs` | Lecture des dossiers : texte, PDF, Word, code, notebooks |
| `src/llm.rs` | Client Ollama |
| `src/gpu.rs` | Détection de la carte graphique et choix du modèle |
| `src/ollama_runtime.rs` | Démarrage et téléchargement d'Ollama et du modèle |
| `src/engine.rs` | Orchestration et événements vers l'interface |
| `src/config.rs` | Réglages |
| `src/main.rs` | Commandes appelées par l'interface |
| `ui/` | Interface (HTML, CSS, JavaScript) |

## Technologies

[Rust](https://www.rust-lang.org) · [Tauri 2](https://tauri.app) · [cpal](https://github.com/RustAudio/cpal) · [Deepgram](https://deepgram.com) · [Ollama](https://ollama.com) · [tokio](https://tokio.rs)
