import QtQuick
import Quickshell
import Quickshell.Hyprland
import Quickshell.Io
import Quickshell.Wayland

// Liquid-glass on-screen keyboard inspired by the Steam Big Picture keyboard.
// Layout mirrors OSK_ROWS in crates/rn-pad-daemon/src/main.rs. Hyprland blurs
// behind this layer (see the rn-pad-osk layer rule in ~/.config/hypr/looknfeel.lua);
// the surfaces below stay translucent so the blur reads as frosted glass.
ShellRoot {
  id: root

  readonly property string statePath: {
    var stateHome = Quickshell.env("XDG_STATE_HOME")
    if (!stateHome || stateHome.length === 0)
      stateHome = Quickshell.env("HOME") + "/.local/state"
    return stateHome + "/rn-pad/osk-state.json"
  }

  property bool oskVisible: false
  property int selectedRow: 0
  property int selectedCol: 0
  property bool shiftOn: false
  property bool capsOn: false
  property bool symbolsOn: false

  // Current Omarchy theme palette (parsed from colors.toml below, so the
  // keyboard follows theme switches). Defaults match vantablack.
  property string themeAccent: "#8d8d8d"
  property string themeForeground: "#ffffff"
  property string themeMuted: "#7a7a7a"
  property string themeBackground: "#000000"

  // token,label,hint,weight — hint is the controller glyph shown like Steam's.
  property var rows: [
    [
      { t: "`", l: "`", h: "~", w: 1 }, { t: "1", l: "1", h: "!", w: 1 },
      { t: "2", l: "2", h: "@", w: 1 }, { t: "3", l: "3", h: "#", w: 1 },
      { t: "4", l: "4", h: "$", w: 1 }, { t: "5", l: "5", h: "%", w: 1 },
      { t: "6", l: "6", h: "^", w: 1 }, { t: "7", l: "7", h: "&", w: 1 },
      { t: "8", l: "8", h: "*", w: 1 }, { t: "9", l: "9", h: "(", w: 1 },
      { t: "0", l: "0", h: ")", w: 1 }, { t: "-", l: "-", h: "_", w: 1 },
      { t: "=", l: "=", h: "+", w: 1 },
      { t: "Backspace", l: "⌫", h: "X", w: 1 }
    ],
    [
      { t: "Tab", l: "Tab", h: "", w: 1 },
      { t: "q", l: "q", h: "", w: 1 }, { t: "w", l: "w", h: "", w: 1 },
      { t: "e", l: "e", h: "", w: 1 }, { t: "r", l: "r", h: "", w: 1 },
      { t: "t", l: "t", h: "", w: 1 }, { t: "y", l: "y", h: "", w: 1 },
      { t: "u", l: "u", h: "", w: 1 }, { t: "i", l: "i", h: "", w: 1 },
      { t: "o", l: "o", h: "", w: 1 }, { t: "p", l: "p", h: "", w: 1 },
      { t: "[", l: "[", h: "{", w: 1 }, { t: "]", l: "]", h: "}", w: 1 },
      { t: "\\", l: "\\", h: "|", w: 1 }
    ],
    [
      { t: "Caps", l: "Caps", h: "RB", w: 1 },
      { t: "a", l: "a", h: "", w: 1 }, { t: "s", l: "s", h: "", w: 1 },
      { t: "d", l: "d", h: "", w: 1 }, { t: "f", l: "f", h: "", w: 1 },
      { t: "g", l: "g", h: "", w: 1 }, { t: "h", l: "h", h: "", w: 1 },
      { t: "j", l: "j", h: "", w: 1 }, { t: "k", l: "k", h: "", w: 1 },
      { t: "l", l: "l", h: "", w: 1 },
      { t: ";", l: ";", h: ":", w: 1 }, { t: "'", l: "'", h: "\"", w: 1 },
      { t: "Enter", l: "↵ Enter", h: "RT", w: 2 }
    ],
    [
      { t: "Shift", l: "⇧", h: "LT", w: 1 },
      { t: "z", l: "z", h: "", w: 1 }, { t: "x", l: "x", h: "", w: 1 },
      { t: "c", l: "c", h: "", w: 1 }, { t: "v", l: "v", h: "", w: 1 },
      { t: "b", l: "b", h: "", w: 1 }, { t: "n", l: "n", h: "", w: 1 },
      { t: "m", l: "m", h: "", w: 1 },
      { t: ",", l: ",", h: "<", w: 1 }, { t: ".", l: ".", h: ">", w: 1 },
      { t: "/", l: "/", h: "?", w: 1 },
      { t: "Shift", l: "Shift ⇧", h: "LT", w: 3 }
    ],
    [
      { t: "Space", l: "", h: "Y", w: 8 },
      { t: "Left", l: "◀", h: "", w: 1 },
      { t: "Right", l: "▶", h: "", w: 1 },
      { t: "Up", l: "▲", h: "", w: 1 },
      { t: "Down", l: "▼", h: "", w: 1 },
      { t: "Close", l: "⌨", h: "L3", w: 2 }
    ]
  ]

  readonly property int gap: 6
  readonly property int pad: 14
  readonly property int cellH: 62
  readonly property int keyboardWidth: 1120
  readonly property int keyboardHeight: 5 * cellH + 4 * gap + 2 * pad

  function symbolOf(k) {
    var map = {
      "`": "~", "1": "!", "2": "@", "3": "#", "4": "$", "5": "%", "6": "^",
      "7": "&", "8": "*", "9": "(", "0": ")", "-": "_", "=": "+",
      "[": "{", "]": "}", "\\": "|", ";": ":", "'": "\"",
      ",": "<", ".": ">", "/": "?"
    }
    return map[k] !== undefined ? map[k] : k
  }

  function mixColor(hex, target, t) {
    function ch(c) { return parseInt(c, 16) }
    function h(v) { return ("0" + Math.round(v).toString(16)).slice(-2) }
    var r = ch(hex.substr(1, 2)) * (1 - t) + ch(target.substr(1, 2)) * t
    var g = ch(hex.substr(3, 2)) * (1 - t) + ch(target.substr(3, 2)) * t
    var b = ch(hex.substr(5, 2)) * (1 - t) + ch(target.substr(5, 2)) * t
    return "#" + h(r) + h(g) + h(b)
  }

  function withAlpha(hex, a) {
    function ch(c) { return parseInt(c, 16) / 255 }
    return Qt.rgba(ch(hex.substr(1, 2)), ch(hex.substr(3, 2)), ch(hex.substr(5, 2)), a)
  }

  function parseTheme(raw) {
    var lines = String(raw || "").split("\n")
    for (var i = 0; i < lines.length; i++) {
      var m = lines[i].match(/^\s*(accent|foreground|muted|background)\s*=\s*"(#[0-9a-fA-F]{6})"/)
      if (!m) continue
      if (m[1] === "accent") root.themeAccent = m[2]
      else if (m[1] === "foreground") root.themeForeground = m[2]
      else if (m[1] === "muted") root.themeMuted = m[2]
      else if (m[1] === "background") root.themeBackground = m[2]
    }
  }

  function displayLabel(key) {
    var k = String(key.t)
    if (k === "Space") return ""
    if (k.length !== 1) return key.l
    if (root.symbolsOn) return root.symbolOf(k)
    if ((root.shiftOn || root.capsOn) && /[a-z]/.test(k)) return k.toUpperCase()
    if (root.shiftOn) return root.symbolOf(k)
    return k
  }

  function rowWeight(row) {
    var total = 0
    for (var i = 0; i < row.length; i++) total += row[i].w || 1
    return total
  }

  function applyState(raw) {
    try {
      var data = JSON.parse(String(raw || "{}"))
      root.oskVisible = data.visible === true
      root.selectedRow = Math.max(0, Math.min(4, Number(data.row) || 0))
      root.selectedCol = Math.max(0, Number(data.col) || 0)
      root.shiftOn = data.shift === true
      root.capsOn = data.caps === true
      root.symbolsOn = data.symbols === true
    } catch (e) {
      root.oskVisible = false
    }
    // Re-read the theme on every state change: theme-set replaces the
    // theme directory wholesale, which kills QFileSystemWatcher's inode
    // watch after the first swap, so watchChanges alone stops following.
    themeFile.reload()
  }

  FileView {
    id: themeFile
    path: Quickshell.env("HOME") + "/.local/state/omarchy/current/theme/colors.toml"
    blockLoading: false
    watchChanges: true
    printErrors: false
    onLoaded: root.parseTheme(text())
    onFileChanged: reload()
  }

  // Safety net for theme switches made while the keyboard stays open.
  Timer {
    interval: 2000
    running: root.oskVisible
    repeat: true
    onTriggered: themeFile.reload()
  }

  FileView {
    id: stateFile
    path: root.statePath
    blockLoading: true
    watchChanges: true
    printErrors: false
    onLoaded: root.applyState(text())
    onFileChanged: reload()
    onLoadFailed: root.oskVisible = false
  }

  Variants {
    model: Quickshell.screens

    PanelWindow {
      required property var modelData

      readonly property bool onFocusedScreen: Hyprland.focusedMonitor !== null
        && Hyprland.focusedMonitor.name === modelData.name

      screen: modelData
      visible: root.oskVisible && onFocusedScreen
      color: "transparent"
      anchors {
        bottom: true
        left: true
        right: true
      }
      implicitHeight: root.keyboardHeight + 28
      exclusionMode: ExclusionMode.Ignore
      mask: Region {}
      WlrLayershell.layer: WlrLayer.Overlay
      WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
      WlrLayershell.namespace: "rn-pad-osk"

      // Frosted-glass slab: translucent gradient fill, bright hairline
      // border, soft shadow. The blur itself comes from Hyprland.
      Rectangle {
        width: root.keyboardWidth
        height: root.keyboardHeight
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 16
        radius: 22
        antialiasing: true
        gradient: Gradient {
          orientation: Gradient.Vertical
          GradientStop { position: 0.0; color: root.withAlpha(root.mixColor(root.themeBackground, root.themeForeground, 0.14), 0.72) }
          GradientStop { position: 0.5; color: root.withAlpha(root.mixColor(root.themeBackground, root.themeForeground, 0.05), 0.80) }
          GradientStop { position: 1.0; color: root.withAlpha(root.themeBackground, 0.88) }
        }
        border.width: 1
        border.color: root.withAlpha(root.mixColor(root.themeAccent, root.themeForeground, 0.35), 0.65)

        Column {
          anchors.fill: parent
          anchors.margins: root.pad
          spacing: root.gap

          Repeater {
            model: root.rows

            Row {
              id: keyRow
              required property var modelData
              required property int index
              readonly property var keys: modelData
              readonly property real totalWeight: root.rowWeight(keys)
              spacing: root.gap
              height: root.cellH

              Repeater {
                model: keyRow.keys

                Rectangle {
                  id: keyCell
                  required property var modelData
                  required property int index
                  readonly property bool selected: root.selectedRow === keyRow.index
                    && root.selectedCol === index
                  readonly property bool latched: (modelData.t === "Caps" && root.capsOn)
                    || (modelData.t === "Shift" && root.shiftOn)

                  width: (root.keyboardWidth - 2 * root.pad - (keyRow.keys.length - 1) * root.gap)
                    * (modelData.w || 1) / keyRow.totalWeight
                  height: root.cellH
                  radius: 12
                  antialiasing: true
                  gradient: Gradient {
                    orientation: Gradient.Vertical
                    GradientStop {
                      position: 0.0
                      color: keyCell.selected
                        ? root.mixColor(root.themeAccent, "#ffffff", 0.55)
                        : root.withAlpha(root.mixColor(root.themeForeground, root.themeBackground, 0.82), 0.20)
                    }
                    GradientStop {
                      position: 1.0
                      color: keyCell.selected
                        ? root.mixColor(root.themeAccent, "#ffffff", 0.22)
                        : root.withAlpha(root.mixColor(root.themeBackground, root.themeForeground, 0.03), 0.55)
                    }
                  }
                  border.width: keyCell.selected ? 0 : 1
                  border.color: keyCell.latched
                    ? root.mixColor(root.themeAccent, root.themeForeground, 0.25)
                    : root.withAlpha(root.mixColor(root.themeForeground, root.themeBackground, 0.70), 0.25)

                  // Shifted symbol stacked over the glyph on its own line
                  // (like Steam's), kept clear of the main label.
                  Column {
                    anchors.centerIn: parent
                    // Shift label left on 1-unit hinted keys so the corner
                    // badge does not cover the text.
                    anchors.horizontalCenterOffset: (modelData.w || 1) === 1 && modelData.h !== "" ? -11 : 0
                    spacing: 1

                    Text {
                      visible: modelData.h !== "" && modelData.t.length === 1
                        && !keyCell.selected && !root.shiftOn && !root.symbolsOn
                      anchors.horizontalCenter: parent.horizontalCenter
                      height: 16
                      text: modelData.h
                      color: root.withAlpha(root.mixColor(root.themeMuted, root.themeForeground, 0.45), 0.95)
                      font.pixelSize: 14
                    }

                    Text {
                      anchors.horizontalCenter: parent.horizontalCenter
                      height: 27
                      text: root.displayLabel(modelData)
                      color: keyCell.selected ? "#0b1220" : root.themeForeground
                      font.pixelSize: modelData.t.length === 1 ? 22 : 16
                      font.weight: keyCell.selected ? Font.DemiBold : Font.Medium
                    }
                  }

                  // Controller hint as a small Vader-style metallic badge
                  // in the key's top corner, clear of the centered label.
                  Rectangle {
                    visible: modelData.h !== "" && modelData.t.length > 1
                    anchors.right: parent.right
                    anchors.rightMargin: 5
                    anchors.top: parent.top
                    anchors.topMargin: 5
                    width: 23
                    height: 23
                    radius: 11.5
                    antialiasing: true
                    gradient: Gradient {
                      orientation: Gradient.Vertical
                      GradientStop { position: 0.0; color: root.mixColor(root.themeAccent, "#ffffff", 0.78) }
                      GradientStop { position: 0.45; color: root.mixColor(root.themeAccent, "#ffffff", 0.38) }
                      GradientStop { position: 0.55; color: root.mixColor(root.themeAccent, "#ffffff", 0.18) }
                      GradientStop { position: 1.0; color: root.mixColor(root.themeAccent, "#ffffff", 0.58) }
                    }
                    border.width: 1.5
                    border.color: keyCell.selected
                      ? root.mixColor(root.themeAccent, "#ffffff", 0.2)
                      : root.withAlpha(root.mixColor(root.themeAccent, "#ffffff", 0.35), 0.9)
                    Text {
                      id: hintText
                      anchors.centerIn: parent
                      text: modelData.h
                      color: "#14181f"
                      font.pixelSize: 11
                      font.weight: Font.Bold
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
