/// BBC Model B keyboard matrix — 8 rows × 10 columns.
///
/// Key address = (row << 4) | col (7-bit value written to Port A).
/// PA bit 7 is the result: 1 = key pressed (active-high).
///
/// Derived from the OS 1.2 key table.
///
/// row\col   0    1    2    3    4    5    6    7    8    9
/// row 0   SHF  CTL   @   BRK  CPS  --   --   ESC   --   --
/// row 1    Q    3    4    5   f4    8   f7    -    ^   LEFT
/// row 2   f0    W    E    T    7    I    9    0    _   DOWN
/// row 3    1    2    D    R    6    U    O    P    [     UP
/// row 4  CAPS   A    X    F    Y    J    K    @    :   RET
/// row 5   --    S    C    G    H    N    L    ;    ]   DEL
/// row 6   TAB   Z  SPACE  V    B    M    ,    .    /   COPY
/// row 7   ESC  f1   f2   f3   f5   f6   f8   f9    \  RIGHT

pub struct KeyMatrix {
    state: [[bool; 10]; 8],
}

impl KeyMatrix {
    pub fn new() -> Self {
        Self {
            state: [[false; 10]; 8],
        }
    }

    pub fn is_pressed(&self, row: u8, col: u8) -> bool {
        if row < 8 && col < 10 {
            self.state[row as usize][col as usize]
        } else {
            false
        }
    }

    pub fn set_key(&mut self, row: u8, col: u8, pressed: bool) {
        if row < 8 && col < 10 {
            self.state[row as usize][col as usize] = pressed;
        }
    }
}

/// Maps a winit 0.28 VirtualKeyCode to (row, col) in the BBC matrix.
/// Key address = (row << 4) | col.
pub fn winit_to_bbc(key: winit::event::VirtualKeyCode) -> Option<(u8, u8)> {
    use winit::event::VirtualKeyCode::*;
    Some(match key {
        // Number row
        Key1 => (3, 0),   // addr 0x30
        Key2 => (3, 1),   // addr 0x31
        Key3 => (1, 1),   // addr 0x11
        Key4 => (1, 2),   // addr 0x12
        Key5 => (1, 3),   // addr 0x13
        Key6 => (3, 4),   // addr 0x34
        Key7 => (2, 4),   // addr 0x24
        Key8 => (1, 5),   // addr 0x15
        Key9 => (2, 6),   // addr 0x26
        Key0 => (2, 7),   // addr 0x27
        Minus => (1, 7),  // addr 0x17
        Equals => (1, 8), // addr 0x18

        // Top row
        Q => (1, 0), // addr 0x10
        W => (2, 1), // addr 0x21
        E => (2, 2), // addr 0x22
        R => (3, 3), // addr 0x33
        T => (2, 3), // addr 0x23
        Y => (4, 4), // addr 0x44
        U => (3, 5), // addr 0x35
        I => (2, 5), // addr 0x25
        O => (3, 6), // addr 0x36
        P => (3, 7), // addr 0x37

        // Home row
        A => (4, 1),          // addr 0x41
        S => (5, 1),          // addr 0x51
        D => (3, 2),          // addr 0x32
        F => (4, 3),          // addr 0x43
        G => (5, 3),          // addr 0x53
        H => (5, 4),          // addr 0x54
        J => (4, 5),          // addr 0x45
        K => (4, 6),          // addr 0x46
        L => (5, 6),          // addr 0x56
        Semicolon => (5, 7),  // addr 0x57
        Apostrophe => (4, 8), // addr 0x48

        // Bottom row
        Z => (6, 1),      // addr 0x61
        X => (4, 2),      // addr 0x42
        C => (5, 2),      // addr 0x52
        V => (6, 3),      // addr 0x63
        B => (6, 4),      // addr 0x64
        N => (5, 5),      // addr 0x55
        M => (6, 5),      // addr 0x65
        Comma => (6, 6),  // addr 0x66
        Period => (6, 7), // addr 0x67
        Slash => (6, 8),  // addr 0x68

        // Brackets / symbols
        LBracket => (3, 8),  // addr 0x38
        RBracket => (5, 8),  // addr 0x58
        Backslash => (7, 8), // addr 0x78
        At => (0, 2),        // addr 0x02
        Grave => (1, 8),     // closest host mapping to BBC '^/~'

        // Special keys
        Escape => (7, 0),               // addr 0x70
        Tab => (6, 0),                  // addr 0x60
        Capital => (4, 0),              // addr 0x40
        LShift | RShift => (0, 0),      // addr 0x00
        LControl | RControl => (0, 1),  // addr 0x01
        Return | NumpadEnter => (4, 9), // addr 0x49
        Back => (5, 9),                 // addr 0x59
        Space => (6, 2),                // addr 0x62

        // BBC function keys f0-f9
        F1 => (2, 0),  // addr 0x20
        F2 => (7, 1),  // addr 0x71
        F3 => (7, 2),  // addr 0x72
        F4 => (7, 3),  // addr 0x73
        F5 => (1, 4),  // addr 0x14
        F6 => (7, 4),  // addr 0x74
        F7 => (7, 5),  // addr 0x75
        F8 => (1, 6),  // addr 0x16
        F9 => (7, 6),  // addr 0x76
        F10 => (7, 7), // addr 0x77

        // Cursor keys
        Up => (3, 9),    // addr 0x39
        Down => (2, 9),  // addr 0x29
        Left => (1, 9),  // addr 0x19
        Right => (7, 9), // addr 0x79

        // Copy key
        End => (6, 9), // addr 0x69

        _ => return None,
    })
}
