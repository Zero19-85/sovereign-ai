// Workload Profile decks: one-click starting points tailored to the probed hardware.
// Every action is a prompt for the AI, so whatever it runs still goes through the safety tier.
import type { GpuInfo, HardwareProfile } from "./api";
import { bytes } from "./format";

export type DeckId = "gaming" | "devops" | "studio" | "health";

export interface DeckAction {
  title: string;
  detail: string;
  prompt: string;
}

export interface Deck {
  id: DeckId;
  name: string;
  icon: string;
  tagline: string;
}

export const DECKS: Deck[] = [
  { id: "gaming", name: "Gaming", icon: "🎮", tagline: "Drivers, frame pacing, background load and game storage." },
  { id: "devops", name: "Web Server / DevOps", icon: "🖧", tagline: "Ports, services, WSL and containers, uptime." },
  { id: "studio", name: "Multimedia Studio", icon: "🎬", tagline: "Encoders, scratch disks, audio and displays." },
  { id: "health", name: "System Health", icon: "🩺", tagline: "Disks, updates, security, startup and memory." },
];

export const isDeckId = (v: unknown): v is DeckId => DECKS.some((d) => d.id === v);

/** The GPU that matters for games and encoding: discrete first, else the first one. */
export function mainGpu(p: HardwareProfile | null): GpuInfo | null {
  if (!p || p.gpus.length === 0) return null;
  return p.gpus.find((g) => !g.integrated) ?? p.gpus[0];
}

function gpuLine(g: GpuInfo): string {
  const vram = g.integrated ? "integrated" : `${bytes(g.dedicatedVramBytes)} VRAM`;
  return `${g.name} (${vram}${g.driverVersion ? `, driver ${g.driverVersion}` : ""})`;
}

const driverTool: Record<string, string> = {
  NVIDIA: "the latest NVIDIA Game Ready / Studio driver (NVIDIA App)",
  AMD: "the latest AMD Software: Adrenalin Edition driver",
  Intel: "the latest Intel Arc / Graphics driver",
};

const encoder: Record<string, string> = {
  NVIDIA: "NVENC",
  AMD: "AMD AMF/VCN",
  Intel: "Intel Quick Sync (QSV)",
};

/** A featured multi-step workflow. `alwaysConfirm`: every change in its chat waits for approval, even in Tier 3. */
export interface DeckWorkflow {
  id: string;
  title: string;
  detail: string;
  steps: string[];
  prompt: string;
  alwaysConfirm: boolean;
}

/** What the GPU supports for upscaling, frame generation and latency, in game-menu terms. */
function gpuTech(g: GpuInfo | null): string {
  if (!g) return "Unknown GPU: detect it first, then pick upscaling (FSR/XeSS work on any GPU) to suit it.";
  const name = g.name.toUpperCase();
  if (g.vendor === "NVIDIA") {
    if (/RTX\s*50/.test(name))
      return "NVIDIA RTX 50 series: DLSS Super Resolution (Quality/Balanced; DLAA if there is headroom), DLSS Ray Reconstruction where ray tracing is on, DLSS Frame Generation / Multi Frame Generation (2x-4x) when the base frame rate is already 60+ fps, and NVIDIA Reflex On + Boost (required with Frame Generation).";
    if (/RTX\s*40/.test(name))
      return "NVIDIA RTX 40 series: DLSS Super Resolution, Ray Reconstruction, DLSS Frame Generation (2x) when the base frame rate is 60+ fps, and NVIDIA Reflex On + Boost.";
    if (/RTX/.test(name))
      return "NVIDIA RTX 20/30 series: DLSS Super Resolution and Ray Reconstruction (no DLSS Frame Generation; FSR Frame Generation is an option in some games), and NVIDIA Reflex On + Boost.";
    return "NVIDIA GTX (no DLSS): FSR or XeSS upscaling, and NVIDIA Reflex On where offered.";
  }
  if (g.vendor === "AMD") {
    if (g.integrated) return "AMD Radeon integrated graphics: FSR upscaling at Performance/Balanced, low-cost settings, and AMD Anti-Lag 2 where the game offers it.";
    if (/RX\s*9\d{3}/.test(name))
      return "AMD Radeon RX 9000 series: FSR 4 (or FSR 3.1) upscaling, FSR Frame Generation when the base frame rate is 60+ fps, and AMD Anti-Lag 2 in games that offer it.";
    return "AMD Radeon: FSR 3.x upscaling, FSR Frame Generation when the base frame rate is 60+ fps, and AMD Anti-Lag 2 in games that offer it.";
  }
  if (g.vendor === "Intel") {
    return g.integrated
      ? "Intel integrated graphics: XeSS or FSR at Performance, low-cost settings and a lower render resolution."
      : "Intel Arc: XeSS 2 upscaling, XeSS Frame Generation and Xe Low Latency where the game offers them.";
  }
  return `${g.name}: FSR or XeSS upscaling, whichever the game offers.`;
}

const OPTIMIZE_STEPS = [
  "Reads your GPU, VRAM and display mode",
  "Finds game config files (.ini / .cfg / .json) on every drive",
  "Proposes per-game graphics, upscaling and latency settings",
  "Backs up each file automatically before it changes",
  "Trims startup apps, tasks and services you don't need while gaming",
];

/** Featured workflows for a deck (the Gaming deck's game-config optimizer). */
export function deckWorkflows(id: DeckId, p: HardwareProfile | null): DeckWorkflow[] {
  if (id !== "gaming") return [];
  const gpu = mainGpu(p);
  const pc = p
    ? `GPU: ${gpu ? gpuLine(gpu) : "none reported"}. CPU: ${p.cpu.name} (${p.cpu.cores} cores). RAM: ${bytes(p.memory.totalBytes)}.`
    : "Hardware: not probed yet; detect it first.";
  const prompt = `Optimize my installed games' config files and trim background bloat for gaming. Every system-changing command in this chat waits for my approval.

This PC: ${pc}
GPU features to use: ${gpuTech(gpu)}

Work in these steps, one reply at a time:

1. Inspect (read-only). Report the GPU and VRAM in use and each display's current resolution and refresh rate. Find my game libraries (Steam libraryfolders.vdf, Epic manifests in C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests, Xbox/EA/GOG/Ubisoft folders) and the games' user config files: Unreal Engine "$env:LOCALAPPDATA\\<Game>\\Saved\\Config\\Windows*\\GameUserSettings.ini" (and Engine.ini), "$env:USERPROFILE\\Documents\\My Games\\*", "$env:USERPROFILE\\Saved Games\\*", "$env:USERPROFILE\\AppData\\LocalLow\\*" (Unity), "$env:APPDATA\\*", Steam "userdata\\<id>\\<appid>\\" and config/cfg/ini/json files under each game's install folder. Search with Get-ChildItem -Recurse -Depth limits and -ErrorAction SilentlyContinue, and list at most the 25 most recently played games: game, config path, last modified. Don't print whole files.

2. Plan. For each game I pick (ask me which, or offer the top 5), read only the relevant graphics keys and propose a table of current value -> new value -> why, tuned for this GPU, its VRAM and my display's resolution and refresh rate: upscaler and quality mode, frame generation, low-latency mode, V-Sync off when frame generation or VRR is used, a frame cap a few fps below the refresh rate, and texture/shadow quality that fits the VRAM. Prefer the game's own settings over vendor overlay apps (no NVIDIA App, Adrenalin or Arc Control overlays; don't install anything).

3. Apply, one file per ${"```"}sovereign-exec block. Write with Set-Content -LiteralPath (or Copy-Item/Out-File) using the full path, with $env: variables allowed but no other variables, so Sovereign backs the file up automatically before writing. Keep the file's encoding and every key you don't change. Skip a game while it is running (check Get-Process). Don't touch files of games with kernel anti-cheat if changing them could flag my account; say so instead. If the game stores settings in the cloud or the registry, tell me.

4. Background bloat. List what starts with Windows (Run keys, Startup folders, logon scheduled tasks, auto-start non-Microsoft services) and what runs now, with publisher and impact. Propose disabling only things that are not needed while gaming, one command each, using reversible methods: the StartupApproved entries Task Manager uses, Disable-ScheduledTask, or Set-Service -StartupType Manual. Never touch security software, drivers, audio, input devices, game launchers I use, or anti-cheat services (EasyAntiCheat, BattlEye, Vanguard, FACEIT).

5. Summary. List every change, where its backup is (Sovereign reports the backup paths after each command), and how to undo it.`;
  return [
    {
      id: "optimize-games",
      title: "Optimize Game Configs & Trim Background Bloat",
      detail: gpu ? `Tuned for ${gpu.name}` : "Tuned for this PC's GPU and display",
      steps: OPTIMIZE_STEPS,
      prompt,
      alwaysConfirm: true,
    },
  ];
}

export function deckActions(id: DeckId, p: HardwareProfile | null): DeckAction[] {
  const gpu = mainGpu(p);
  const ram = p ? bytes(p.memory.totalBytes) : "my";
  const hdds = p?.disks.filter((d) => d.kind === "HDD") ?? [];
  const nvme = p?.disks.find((d) => d.kind === "NVMe SSD") ?? p?.disks.find((d) => d.kind === "SSD") ?? null;
  const unhealthy = p?.disks.filter((d) => d.health !== "Healthy" && d.health !== "Unknown") ?? [];
  const out: DeckAction[] = [];

  switch (id) {
    case "gaming":
      if (gpu && !gpu.integrated) {
        out.push({
          title: `${gpu.vendor} driver check`,
          detail: gpuLine(gpu),
          prompt: `My GPU is ${gpuLine(gpu)}. Check the installed driver version and date, compare it with ${driverTool[gpu.vendor] ?? "the vendor's latest driver"}, and tell me whether updating is worth it for gaming. Don't install anything.`,
        });
      } else {
        out.push({
          title: "Integrated graphics tuning",
          detail: gpu ? gpu.name : "No discrete GPU found",
          prompt: `This PC games on integrated graphics${gpu ? ` (${gpu.name})` : ""}. Find safe settings that free up GPU and CPU headroom for games (power plan, background apps, shared memory) and explain each before changing anything.`,
        });
      }
      out.push({
        title: "Background load audit",
        detail: "Apps and services stealing CPU/GPU while gaming",
        prompt: "Find the apps, overlays and services using CPU, GPU or disk in the background right now that could cause stutter in games. Rank them and suggest what is safe to close or disable.",
      });
      out.push({
        title: "Game Mode, HAGS & power plan",
        detail: "Windows settings that affect frame pacing",
        prompt: "Check Game Mode, Hardware-accelerated GPU scheduling, Variable refresh rate, the active power plan and Xbox Game Bar capture settings. Report each with its current value and a recommendation for gaming.",
      });
      out.push({
        title: "Monitor refresh rates",
        detail: "Make sure every display runs at its maximum",
        prompt: "List my displays with their current and maximum supported refresh rates and resolutions, and tell me if any is running below its best mode.",
      });
      if (p?.cpu.name.includes("X3D")) {
        out.push({
          title: "X3D V-Cache readiness",
          detail: p.cpu.name,
          prompt: `My CPU is an ${p.cpu.name}. Check that the AMD chipset driver is installed and current and that Windows Game Mode is on, which X3D CPUs rely on for game scheduling.`,
        });
      }
      out.push({
        title: "Where are my games installed?",
        detail: hdds.length && nvme ? `HDD ${hdds[0].model} vs ${nvme.kind} ${nvme.model}` : "Find Steam / Epic / Xbox libraries",
        prompt: `Find my Steam, Epic, EA and Xbox game library folders and which drive each is on${hdds.length ? ` (I have a hard drive: ${hdds.map((d) => d.model).join(", ")}; games on an HDD load slowly)` : ""}. Show the biggest games per drive.`,
      });
      break;

    case "devops":
      out.push({
        title: "Listening ports & firewall",
        detail: "What is exposed, and to whom",
        prompt: "List every process listening on a TCP/UDP port, with its PID, path and whether a Windows Firewall rule allows it from outside. Flag anything listening on 0.0.0.0 that looks unexpected.",
      });
      out.push({
        title: "Web servers on this PC",
        detail: "IIS, nginx, Apache, Caddy, Node, Python…",
        prompt: "Find any web or app servers running or installed on this PC (IIS sites and app pools, nginx, Apache, Caddy, Node, Python, .NET Kestrel) and the ports and bindings they use.",
      });
      out.push({
        title: "WSL, Docker & Hyper-V",
        detail: p ? `${p.cpu.threads} threads · ${ram} RAM to share` : "Virtualization status",
        prompt: `Check the status of WSL (distros, version, .wslconfig limits), Docker Desktop and Hyper-V, and how much CPU and memory they are using. This PC has ${p ? `${p.cpu.threads} CPU threads and ${ram} of RAM` : "unknown resources"}; suggest sensible limits.`,
      });
      out.push({
        title: "Uptime & pending reboots",
        detail: "Windows Update and restart planning",
        prompt: "Report uptime, whether a reboot is pending (Windows Update, file rename operations, component servicing), and the active hours / restart policy, so I can plan maintenance for a server.",
      });
      out.push({
        title: "SSH & remote access",
        detail: "OpenSSH, RDP and their firewall rules",
        prompt: "Check whether OpenSSH Server and Remote Desktop are enabled, what ports and authentication they use, and which firewall rules allow them. Recommend hardening steps without changing anything yet.",
      });
      break;

    case "studio": {
      const enc = gpu ? encoder[gpu.vendor] : undefined;
      out.push({
        title: enc ? `${enc} encoder setup` : "Hardware encoder check",
        detail: gpu ? gpuLine(gpu) : "No GPU found",
        prompt: gpu
          ? `My GPU is ${gpuLine(gpu)}. Check that ${enc ?? "its hardware encoder"} is available to OBS, Premiere Pro and DaVinci Resolve (driver, codecs like AV1/HEVC), and recommend encoder settings for recording and streaming.`
          : "Check which hardware video encoders this PC has and recommend settings for recording and streaming.",
      });
      out.push({
        title: "Scratch & cache disks",
        detail: nvme ? `Fastest: ${nvme.kind} ${nvme.model}` : "Find the best disk for caches",
        prompt: `Show free space on every drive and find the media cache and scratch folders used by Premiere Pro, After Effects, DaVinci Resolve, Lightroom and OBS recordings, with their sizes.${nvme ? ` My fastest disk is the ${nvme.kind} ${nvme.model}; tell me whether caches are on it.` : ""}`,
      });
      out.push({
        title: "Audio devices for recording",
        detail: "Sample rates, exclusive mode, latency",
        prompt: "List my audio input and output devices with their default formats (sample rate, bit depth), which ones are default, and any enhancements that add latency for recording or a DAW.",
      });
      out.push({
        title: "Display color & HDR",
        detail: "Profiles, HDR and resolution per display",
        prompt: "For each display, report resolution, refresh rate, HDR status, bit depth and the color profile in use, and point out anything that matters for color-accurate editing.",
      });
      out.push({
        title: "Memory headroom for editing",
        detail: `${ram} RAM`,
        prompt: `I edit media on a PC with ${ram} of RAM. Show what is using memory now and how much is free for an editing session, and suggest what to close first.`,
      });
      break;
    }

    case "health":
      out.push({
        title: "Full health check",
        detail: "Disks, updates, Defender, recent errors",
        prompt: "Run a read-only health check: disk health and free space, Windows Update status, Microsoft Defender status and last scan, and critical/error events from the System log in the last 48 hours. Summarize what needs attention.",
      });
      for (const d of unhealthy) {
        out.push({
          title: `Disk ${d.number} reports ${d.health}`,
          detail: `${d.model} · ${d.kind}`,
          prompt: `Windows reports disk ${d.number} (${d.model}, ${d.kind}) as ${d.health}. Check its reliability counters and SMART-style data and tell me how urgent this is and what to back up.`,
        });
      }
      if (nvme) {
        out.push({
          title: `${nvme.kind} wear & temperature`,
          detail: nvme.model,
          prompt: `Check the wear level, temperature, read/write errors and power-on hours of my ${nvme.kind} ${nvme.model}, and confirm TRIM is enabled.`,
        });
      }
      for (const d of hdds) {
        out.push({
          title: "Hard drive health & defrag",
          detail: `${d.model} · ${bytes(d.sizeBytes)}`,
          prompt: `Check the health and reliability counters of my hard drive ${d.model} (${bytes(d.sizeBytes)}) and its scheduled optimization (defrag) status.`,
        });
      }
      out.push({
        title: "Startup & boot time",
        detail: "What launches with Windows",
        prompt: "List the apps, scheduled tasks and services that start with Windows, with their publisher and estimated impact, and show the last boot duration from the event log.",
      });
      out.push({
        title: "Memory pressure",
        detail: `${ram} RAM`,
        prompt: `What is using my ${ram} of RAM right now? Show the top processes by working set and commit, the page file size, and whether the system is under memory pressure.`,
      });
      if (p?.machine.isPortable) {
        out.push({
          title: "Battery health",
          detail: "Design vs full-charge capacity",
          prompt: "Create a battery report and tell me the design capacity, current full-charge capacity, cycle count and what that means for battery health.",
        });
      }
      out.push({
        title: "System file integrity",
        detail: "Read-only verification first",
        prompt: "Verify Windows system file integrity with a read-only check first (sfc /verifyonly and DISM /CheckHealth) and explain the results before proposing any repair.",
      });
      break;
  }
  return out;
}
