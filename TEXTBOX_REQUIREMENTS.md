# Textbox Requirements

This checklist is based on the textbox-specific rows in the linked comparison
table and describes this checkout, not the table's Vizia 0.5.0 baseline. Other
widget and general accessibility criteria from the comparison are out of scope.
`[x]` means the source supports the behavior; it does not imply a full manual
Windows run.

| Requirement | Current branch | Notes / remaining gap |
|---|---|---|
| COLRv1 emoji rendering | [x] | Text is shaped through Skia's color-font-capable path. |
| Windows emoji picker | Excluded | Not tested per request; IME is enabled while a textbox is editing. |
| Emoji picker positioning | N/A | OS picker behavior is outside the textbox's control. |
| ClearType on Windows | [ ] | Skia's GPU surface does not guarantee Windows LCD ClearType; keep Skia and document this limitation. |
| Sharp caret | [x] | Drawn as a one-physical-pixel rectangle at a rounded coordinate. |
| Caret blinks | [x] | The caret timer toggles visibility while editing. |
| Up/Down navigation reaches lines correctly | [x] | Delegated to Parley's `PlainEditor` cursor driver. |
| Vertical navigation preserves the x coordinate | [x] | Delegated to Parley's `PlainEditor` cursor driver. |
| Vertical navigation remembers mouse-positioned caret x | [x] | Point placement and subsequent vertical movement use the same Parley editor state. |
| Newline insertion and caret tracking | [x] | Multiline insertion goes through `PlainEditorDriver::insert_or_replace_selection`. |
| Pasting preserves newline count | [x] | Clipboard text is inserted without normalizing its newline characters. |
| Ctrl+Right skips the following space on Windows | [x] | Ctrl+Right uses word-right movement rather than grapheme movement. |
| End reaches the end of the line | [x] | End is mapped to Parley's `move_to_line_end`. |
| Ctrl+Home / Ctrl+End | [x] | These move to document boundaries; unmodified Home/End retain line-boundary behavior. |
| Page Up / Page Down | [x] | Multiline textboxes move by visible page height using repeated Parley vertical moves, retaining preferred x. |
| Undo | [x] | Textbox-local history restores text and selection; adjacent typing coalesces for 750 ms. Ctrl+Z invokes undo. |
| Redo | [x] | Redo restores the text and selection snapshot after undo; Ctrl+Y invokes it on Windows. |
| Ctrl+Shift+Z redo | [x] | Supported on Windows; Cmd+Shift+Z is supported on macOS. |
| Alt+Backspace undo | [x] | Invokes the existing undo history on Windows. |
| Shift+Delete cut | [x] | Reuses the existing cut and clipboard event path. |
| Korean text input | [x] | IME preedit/commit events feed the complex-script-enabled editor. |
| Japanese IME composition | [x] | IME preedit/commit events feed the same editor path. |
| Dictionary-based word segmentation | [x] | Ctrl+Left/Right and word deletion use ICU4X auto-segmentation. |
| Korean word selection | [x] | Uses the ICU4X word-like segment containing the caret. |
| Double-click selection available | [x] | A left double-click selects the word at the pointer. |
| Double-click targets the correct character | [x] | The pointer is hit-tested before selecting the word. |
| Double-click includes the following space (Windows) | [x] | Selects one following ASCII space when present. |
| Slight double-click drag removes the trailing space in either direction | [x] | Pointer extension remains word-based and drops the initial trailing space. |
| Selection adjustment after double-click stays word-based | [x] | Shift+Left/Right continues by ICU word boundaries; ordinary caret/pointer hits end word-selection mode. |
| Triple-click selection available | [x] | A left triple-click selects the paragraph. |
| Selected text can be dragged | [ ] | The current window/view event API has no text drag-source/transfer support. |
| Text can be dropped into the textbox | [ ] | The current window/view event API has no text drop-target/transfer support. |
| Text stays inside the textbox | [x] | Text drawing is clipped to the textbox shape and padded content bounds. |
| Text wraps within the textbox | [x] | `Textbox::new_multiline(..., true)` enables wrapping. |
| Textbox scrolling | [x] | Caret visibility moves the text inside the viewport; mouse-wheel scrolling is not implemented. |
| Selecting text scrolls the textbox | [x] | Selection focus uses the same caret-visibility adjustment. |
| IME window positioning | [x] | The platform IME cursor area uses Parley caret geometry, padding/alignment, and text scrolling. |
| Context menu available | [x] | Right-click opens a Vizia popup with Cut, Copy, Paste, and Select All. |
| Context menu themed | [x] | Uses existing Vizia `Menu` and `MenuButton` styles. |
| Context menu opens via keyboard | [x] | The Context Menu key and Shift+F10 open the textbox menu. |
| Keyboard-opened context menu appears at caret | [x] | Uses a caret-anchored popover based on the current IME caret coordinates. |
| Can render 汉 | [x] | Text uses the existing Skia font-fallback path. |
| Accessibility tree exposed | [x] | Textboxes expose an input node and line-level text-run nodes. |
| Textbox has an editable-text role | [x] | Single-line and multiline controls expose their corresponding text-input roles. |
| Textbox value exposed | [x] | The input node exposes its value and text runs expose line content. Masked password values are redacted. |
| Element bounds reported correctly | [x] | Textbox and text-run bounds include ancestor transforms, padding/alignment, and internal text scrolling. |
| Textbox can be edited through accessibility | [x] | AccessKit `SetValue` updates text; `SetTextSelection` updates the caret/selection. |
| Read-only state exposed through accessibility | [x] | Read-only textboxes set AccessKit's read-only state. |
| Disabled state exposed through accessibility | [x] | The accessibility system maps the disabled style state. |
| `IsOffscreen` reported correctly | [ ] | AccessKit has no explicit `IsOffscreen` node property in the version used; report accurate bounds and leave offscreen derivation to the platform adapter. |
| Password secret is not exposed through accessibility | [x] | A masked single-line textbox uses `PasswordInput`; the value and text-run content contain masking characters only. |
| Password can be set through accessibility | [x] | AccessKit `SetValue` is handled through the normal textbox edit path. |

The checklist records source-level support. IME behavior, rendering quality,
native accessibility output, and input-device behavior still need an
interactive Windows run for final confirmation. Drag-and-drop, ClearType, and
explicit `IsOffscreen` reporting remain documented limitations; the emoji
picker is excluded from this run.
