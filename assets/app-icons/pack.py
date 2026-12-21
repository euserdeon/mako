"""Packs the icons for Mako: `python pack.py <folder>`.

Each `.icns` goes there without its two largest pictures (the Dock shows at most 256 pixels), and
`names.txt` has every other name Mako may know an app by, with the file it is for.
"""
import json
import pathlib
import re
import struct
import sys

here, out = pathlib.Path(__file__).parent, pathlib.Path(sys.argv[1])
ALSO = {
    "vscode": "code vscode", "chrome": "chrome", "edge": "msedge", "windows-terminal": "windowsterminal terminal wt",
    "vlc": "vlcmediaplayer", "whatsapp": "whatsappdesktop whatsapproot", "proton-vpn": "protonvpnclient",
    "epic-games": "epicgameslauncher", "obs-studio": "obs64 obs32 obs", "fl-studio": "fl64 fl flstudio64",
    "vegas-pro": "vegas vegas230 vegas220 vegas210", "roblox": "robloxplayer robloxplayerbeta",
    "roblox-studio": "robloxstudiobeta robloxcreate", "microsoft-teams": "msteams teams", "xbox": "xboxpcapp gamingapp",
    "microsoft-store": "winstoreapp windowsstore", "word": "winword", "powerpoint": "powerpnt", "outlook": "olk outlookforwindows",
    "access": "msaccess", "powershell": "windowspowershell pwsh", "amd-software": "radeonsoftware amdsoftwareadrenalinedition",
    "logitech-g-hub": "lghub", "cpu-z": "cpuz cpuzx64", "ubisoft-connect": "upc", "nodejs": "node",
    "file-explorer": "explorer fileexplorer windowsexplorer exploradordearquivos", "docker": "dockerdesktop",
    "cheat-engine": "cheatenginex8664 cheatenginex8664sse4avx2 cheatenginei386", "free-download-manager": "fdm",
    "youtube-music": "youtubemusicdesktopapp", "telegram": "telegramdesktop", "copilot": "microsoftcopilot",
    "battle-net": "battlenet battlenetlauncher", "ea-app": "eadesktop ea", "gog-galaxy": "galaxyclient", "riot-client": "riotclientservices riotclientux",
    "league-of-legends": "leagueclient leagueclientux leagueoflegends", "valorant": "valorantwin64shipping", "counter-strike-2": "cs2",
    "dota-2": "dota2", "fortnite": "fortniteclientwin64shipping", "minecraft": "minecraftlauncher minecraftforwindows minecraftwindows",
    "intellij-idea": "idea64 idea", "pycharm": "pycharm64", "webstorm": "webstorm64", "rider": "rider64", "clion": "clion64", "goland": "goland64",
    "phpstorm": "phpstorm64", "datagrip": "datagrip64", "rubymine": "rubymine64", "android-studio": "studio64", "visual-studio": "devenv",
    "sublime-text": "sublimetext subl", "neovim": "nvim nvimqt", "davinci-resolve": "resolve", "premiere-pro": "adobepremierepro",
    "after-effects": "afterfx", "acrobat": "acrord32 acrobat adobeacrobat", "unreal-engine": "unrealeditor ue4editor", "7-zip": "7zfm 7zipfilemanager",
    "powertoys": "powertoyssettings", "teamspeak": "ts3clientwin64 teamspeak3", "signal": "signaldesktop", "slack": "slack", "zoom": "zoomworkplace",
    "libreoffice": "soffice", "lo-writer": "swriter", "lo-calc": "scalc", "lo-impress": "simpress", "apple-music": "applemusicwin", "itunes": "itunes",
    "streamlabs": "streamlabsdesktop streamlabsobs", "elgato": "streamdeck elgatostreamdeck", "razer-synapse": "razerappengine razersynapse3",
    "corsair-icue": "icue", "nvidia-app": "nvidiaapp nvcplui", "rockstar-games": "rockstargameslauncher", "kingston-ssd": "kingstonssdmanagerx64",
    "filezilla": "filezillaftpclient", "tor-browser": "torbrowser", "zen-browser": "zen", "duckduckgo": "duckduckgobrowser",
    "google-drive": "googledrivefs", "jetbrains-toolbox": "jetbrainstoolbox", "handbrake": "handbrakewindows", "krita": "krita",
    "affinity": "affinity2", "unity": "unityhub", "godot": "godotengine", "cinema-4d": "cinema4d", "bitwarden": "bitwardendesktop",
    "keepassxc": "keepassxc", "quick-share": "nearbyshare", "game-pass": "xboxgamepass", "hyper-v": "virtmgmt gerenciadordohyperv hypervmanager",
    "blender": "steamrungameid365670", "utorrent": "utorrentweb", "fluxer": "fluxercanary", "microsoft-defender": "sechealthui windowssecurity segurancadowindows securityhealth", "redragon": "redragonk552rgbpro", "onedrive": "microsoftonedrive",
    "clipchamp": "microsoftclipchamp", "power-bi": "pbidesktop powerbidesktop", "sql-server": "ssms", "notepad-plus-plus": "notepadplusplus",
}
VENDORS = ("Microsoft ", "Google ", "Adobe ", "Autodesk ", "Oracle ", "Epic ", "ASUS ", "Mozilla ")
ADOBE = "photoshop illustrator premiere-pro after-effects indesign lightroom audition acrobat dreamweaver animate bridge".split()
OFFICE = "word excel powerpoint outlook onenote access project visio".split()


def key(name):
    return re.sub(r"[\W_]", "", name.lower().replace("+", "plus").replace("#", "sharp"))


names = {}
apps = json.loads((here / "icons.json").read_text("utf-8"))
own = {key(app["slug"]) for app in apps}
out.mkdir(parents=True, exist_ok=True)
for app in apps:
    slug, name = app["slug"], re.sub(r"\s*\(.*\)", "", app["name"])
    also = [name] + ALSO.get(slug, "").split() + [name.removeprefix(vendor) for vendor in VENDORS if name.startswith(vendor)]
    also += ["adobe" + slug] * (slug in ADOBE) + ["microsoft" + slug] * (slug in OFFICE)
    for other in also:
        other = key(other)
        if other and other not in own:
            names.setdefault(other, slug)
    data, kept, at = (here / f"{slug}.icns").read_bytes(), b"", 8
    while at < len(data):
        kind, length = data[at:at + 4], struct.unpack(">I", data[at + 4:at + 8])[0]
        if kind not in (b"ic09", b"ic10", b"ic14"):
            kept += data[at:at + length]
        at += length
    (out / f"{slug}.icns").write_bytes(b"icns" + struct.pack(">I", len(kept) + 8) + kept)
(out / "names.txt").write_text("".join(f"{other} = {slug}\n" for other, slug in sorted(names.items())), "utf-8")
size = sum(file.stat().st_size for file in out.iterdir())
print(len(apps), "icons,", len(names), "other names,", size // 2**20, "MB")
