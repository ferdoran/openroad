# resinfo — the classic UI grammar (`Media/resinfo/*.txt`)

The 247 `resinfo/*.txt` files are the classic (pre-4th-gen) UI's own layout
data: every window, every control, its rect, art path, colours and string key.
This page documents **how to read them**, because the naive reading is wrong in
a way that bites exactly where it matters.

## Grammar

```
Interface Text                      <- fixed header line
Section = Create,"0","0"            <- a named section
{
    GDR_BTN_CLOSE:CIFButton         <- a block: Name:Class
    {
        ClientRect=RECT,"0,0,0,0"   <- Key=TYPE,"value" lines
        …
    }
}
```

Value types: `INTEGER`, `STRING`, `POINT` (2 numbers), `RECT` (x,y,w,h),
`COLOR` (a,r,g,b — **alpha first**).

## Read blocks by key name, never by line offset

Keys inside a block are emitted **alphabetically**, and the key *set* varies, so
a key's line position varies with it. A census over all **3740** blocks:

| `Rect=` offset from the block header | blocks |
|---|---:|
| +9 | 3403 |
| +10 | 16 |
| +11 | 305 |
| +13 | 15 |
| +17 | 1 |

There are seven key-sets (base ×3259, `CommandID`+`HelpString` ×302,
`StretchType` ×169, the animation set ×6, `ADDID` ×2, two malformed). Both
`CommandID` (sorts before `DDJ`) and `HelpString` (before `ID`) push `Rect`
down — so **the 337 exceptions are precisely the interactive controls**:
buttons, slots, anything carrying a help string. A `lines[n + 9]` reader is
wrong on every one of them, silently.

Use `client/src/assets/resinfo/interface_text::parse_sections`, which is
key-driven, and ask a block for `entries.get("Rect")`.

## Three traps the corpus actually contains

1. **`grep -a` semantics.** `ifoption_quit.txt` is plain CRLF text that grep's
   binary heuristic rejects; without `-a` its 4 blocks silently vanish from any
   census.
2. **A stray trailing period.** `ifallianceguild.txt:78` is
   `SubSection=STRING,"".` — a regex anchored on `"$` does not match it at all.
3. **Literal `\n` sequences.** 1160 occurrences across 28 files store multi-line
   strings as the two characters `\` and `n`; read verbatim, every one collapses
   into a run-on line.

Malformed lines are skipped with a warning rather than being fatal: this is
user-supplied PK2 data, and the corpus is known to contain malformed blocks.

## Status in openroad

`InterfaceTextLoader` is registered (`client/src/assets/mod.rs`), before
`TextDataLoader`, which also claims `txt`: a load typed as
`Handle<InterfaceText>` resolves by asset type, so the two never compete. The
loader decodes the bytes lossily (a stray CP949 byte no longer truncates the
file) and also accepts a UTF-8 or UTF-16LE BOM.

`client/src/plugins/hud/layout.rs` spawns HUD controls straight from a loaded
file: one absolutely placed UI node per control, painted from its own `Rect`,
`DDJ` (a single image, a `CIFNormalTile` tile, or an 8-piece frame when the
path ends in `_`), `UV_LT`/`UV_RB` atlas cut, `Text` key, `FontColor` and `HAlign`/`VAlign`.
The first control listed draws on top. A `Rect` with a zero width or height
(`0,299,0,0`) means "art-sized": the node takes the image's (or its UV cut's)
pixel size once loaded; most buttons and decorations are authored that way.
`Color` is **not** a tint: sibling controls carry unrelated random values, some
not even valid colours (`255,207,364,303`), so it reads as an editor colour and
art is drawn untinted. A
window requests its file through `HudLayouts`, picks the controls it wants
(`section_with`, `control`, `control_by_id`), and binds behaviour through the
returned entities, by name or by `ID`, the way the original's window code finds
its children.

Consumers so far:

- the skill window: page chrome and board frame (`ifskill.txt` `Create`), the
  SP bar (`MainSkillWnd`), the mastery header band and the rows' scroll region
  (`ifskillboard.txt`), and the tab caption (`ifskill_mastery.txt`);
- the party page's static part (`ifparty.txt`): sub-frame, tiles, message
  board, mode lines and the three footer buttons.

The rest of the HUD still uses transcribed constants; windows move over one at
a time.
