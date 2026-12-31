# Steamworks Graphical Assets Upload Guide

**App:** Men Among Gods - Reforged (`4665990`)
**Portal:** https://partner.steamgames.com/apps/landing/4665990

All assets in this folder are generated from existing project artwork (`client/assets/gfx/`) and gameplay screenshots by running:

```bash
python3 scripts/generate_steam_assets.py
```

---

## Important Note for Private Beta / Unreleased Apps

Steam splits graphical assets across **two separate admin sections**, and each has its own **Publish** step:

1. **Edit Steamworks Settings** (client/desktop icons) — publishes immediately for you and beta key holders even while the store page is hidden.
2. **Edit Store Page → Graphical Assets** (Library capsules/hero/logo, Store capsules, Screenshots) — you can upload and save everything now, and click **Publish → Prepare for Publishing → Publish to Steam** on the Store Page side, **but** note that Valve only serves Store/Library art to the desktop Steam client after the Store Page has passed review and been set live (e.g., "Coming Soon" or released). Until then, uploading them now ensures everything is ready and satisfies the Store Page checklist, while the Client Icons under **Edit Steamworks Settings** will populate immediately for your installed app.

---

## Part 1: Client & Community Icons (Shows up first in Steam Client & OS)

Where to go: **App Landing (`4665990`) → Edit Steamworks Settings → Installation → Client Images**

| Steamworks Field | File to Upload | Notes |
|---|---|---|
| **Shortcut Icon** *(New Shortcut Icon)* | `01_client_and_community_icons/client_icon.ico` | Multi-res `.ico` (16, 32, 48, 64, 128, 256px, transparent edges). **Uncheck** *"Convert shortcut icon to app icon at upload time"* so Steam doesn't replace the transparent corners with harsh black. |
| **App Icon** *(New App Icon)* | `01_client_and_community_icons/app_icon_184x184.jpg` | Exact 184×184 JPG with clean dark charcoal backdrop |
| **Mac Icon** *(New ICNS)* | `01_client_and_community_icons/mac_icon.icns` | `.icns` (16–1024px, transparent edges) |
| **Linux Icons** *(New ZIP)* | `01_client_and_community_icons/linux_icons.zip` | `.zip` with 16, 24, 32, 48, 64, 96, 128, 256px PNGs |

After uploading:
1. Click **Save** at the bottom of the page.
2. Go to the **Publish** tab in **Edit Steamworks Settings** → **Prepare for Publishing** → **Publish to Steam**.

---

## Part 2: Steam Library Assets (Steam Library Grid, Recent Games & Game Page Banner)

Where to go: **App Landing (`4665990`) → Edit Store Page → Graphical Assets → Library Assets**

| Steamworks Field | File to Upload | Dimensions | Notes |
|---|---|---|---|
| **Library Capsule** | `02_library_assets/library_capsule_600x900.png` | 600×900 PNG | Vertical cover in Library grid & collections |
| **Library Header** | `02_library_assets/library_header_920x430.png` | 920×430 PNG | Wide card in Recent Games & horizontal views |
| **Library Hero** | `02_library_assets/library_hero_3840x1240.png` | 3840×1240 PNG | Wide banner at top of your Library game page (no text, per Valve rules) |
| **Library Logo** | `02_library_assets/library_logo_1280x720.png` | 1280×720 RGBA PNG | Transparent crest + title layered over Library Hero |

After uploading the **Library Hero** and **Library Logo**:
- Use Steamworks' interactive **Logo Position** preview tool right below the uploads to position the logo (centered-bottom or bottom-left at ~40–50% width works great over the stronghold archway).
- Click **Save** at the bottom of the page.

---

## Part 3: Store Page Capsules

Where to go: **App Landing (`4665990`) → Edit Store Page → Graphical Assets → Store Assets**

| Steamworks Field | File to Upload | Dimensions | Notes |
|---|---|---|---|
| **Header Capsule** | `03_store_capsules/header_capsule_920x430.png` | 920×430 PNG | Top of Store Page, recommendations, Big Picture |
| **Small Capsule** | `03_store_capsules/small_capsule_462x174.png` | 462×174 PNG | Search results & lists (high-contrast title for small scaling) |
| **Main Capsule** | `03_store_capsules/main_capsule_1232x706.png` | 1232×706 PNG | Featured carousels |
| **Vertical Capsule** | `03_store_capsules/vertical_capsule_748x896.png` | 748×896 PNG | Seasonal sales & browse grids |
| **Page Background** *(optional)* | `03_store_capsules/page_background_1438x810.png` | 1438×810 PNG | Subtle darkened gothic backdrop for Store Page |

Click **Save** at the bottom of the page.

---

## Part 4: Store Page Screenshots (Minimum 5 Required)

Where to go: **App Landing (`4665990`) → Edit Store Page → Graphical Assets → Screenshots**

Upload all 5 files from `04_store_screenshots/` (all exact 1920×1080 PNGs):
1. `01_temple_of_skua.png` — Temple of Skua & courtyard
2. `02_aston_minimap.png` — Isometric world with interactive minimap
3. `03_wilderness_path.png` — Wilderness road & city guards
4. `04_aston_tavern.png` — Aston tavern & cobblestone streets
5. `05_character_creation.png` — Class selection & lore preview

> **Tip before going public:** Screenshots `01`–`04` come from automated test runs and show test character names (`Spidrmbrlx` / `Perfuivvnl`) and teleport chat messages. They are great for filling the checklist now; before setting the Store Page public ("Coming Soon" or Launch), consider swapping them for fresh live gameplay captures (combat, dungeon delving, casting spells, trading/group play).

---

## Part 5: Save, Publish & Clear Local Steam Cache

1. In **Edit Store Page**, go to the **Publish** tab → **Prepare for Publishing** → **Publish to Steam** (this publishes your draft Store/Library metadata; it does **not** release the game publicly or make the store page "Coming Soon" unless you explicitly submit/release the store page).
2. Restart the desktop Steam client (**Steam → Exit**, then reopen) so it refreshes icons/artwork.
3. If your local Steam client still shows stale blank placeholders after publishing, clear the local cache for App `4665990` and restart Steam:
   - **macOS:** `rm -rf ~/Library/Application\ Support/Steam/appcache/librarycache/4665990*`
   - **Windows:** Delete `4665990*` inside `C:\Program Files (x86)\Steam\appcache\librarycache\`
   - **Linux:** `rm -rf ~/.local/share/Steam/appcache/librarycache/4665990*`
