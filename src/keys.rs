// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Atalhos de teclado (codigos de tecla do Windows, que tambem viajam pela rede).

/// Atalho: mods = 1 shift, 2 ctrl, 4 alt (mesmo formato do controle de atalho do Windows).
#[derive(Clone, Copy, PartialEq)]
pub struct Hk {
    pub mods: u32,
    pub vk: u32,
}

/// Padroes: voltar = Ctrl+Alt+Pause, alternar = Ctrl+Alt+Insert, sair = Ctrl+Alt+Q, enviar = Ctrl+Alt+M,
/// segurar = Scroll Lock, travar a borda = Ctrl+Alt+Home
/// (as letras com Ctrl+Alt costumam estar em uso por outros programas).
pub const DEFAULT_HK: [Hk; 6] = [
    Hk { mods: 6, vk: 0x13 },
    Hk { mods: 6, vk: 0x2D },
    Hk { mods: 6, vk: 0x51 },
    Hk { mods: 6, vk: 0x4D },
    Hk { mods: 0, vk: 0x91 }, // segurar: Scroll Lock
    Hk { mods: 6, vk: 0x24 },
];
pub fn hk_name(h: Hk) -> String {
    let mut s = String::new();
    if h.mods & 2 != 0 { s += "Ctrl+"; }
    if h.mods & 4 != 0 { s += "Alt+"; }
    if h.mods & 1 != 0 { s += "Shift+"; }
    let key = match h.vk {
        0x13 => "Pause".to_string(),
        0x03 => "Break".to_string(),
        0x23 => "End".to_string(),
        0x24 => "Home".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x25 => "Esquerda".to_string(),
        0x26 => "Cima".to_string(),
        0x27 => "Direita".to_string(),
        0x28 => "Baixo".to_string(),
        0x20 => "Espaco".to_string(),
        0x91 => "ScrollLock".to_string(),
        0xA0 | 0xA1 => "Shift direito".to_string(),
        0xA2 | 0xA3 => "Ctrl direito".to_string(),
        0xA4 | 0xA5 => "Alt direito".to_string(),
        0x70..=0x87 => format!("F{}", h.vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => (h.vk as u8 as char).to_string(),
        v => format!("tecla {v:#x}"),
    };
    s + &key
}


/// Tecla que chega do Windows (codigo virtual, scancode, estendida) -> codigo de tecla do Linux
/// (evdev). O scancode do teclado do Windows e quase sempre o proprio codigo do Linux; as
/// teclas "estendidas" (setas, Home, Ctrl/Alt da direita...) e as de midia tem tabela propria.
#[cfg_attr(windows, allow(dead_code))]
pub fn evdev_key(vk: u16, sc: u16, ext: bool) -> Option<u16> {
    // Pause chega com o scancode do NumLock (0x45) sem a marca de estendida
    if vk == 0x13 {
        return Some(119);
    }
    if ext {
        let k = match sc {
            0x1C => 96,  // Enter do teclado numerico
            0x1D => 97,  // Ctrl direito
            0x35 => 98,  // / do teclado numerico
            0x37 => 99,  // Print Screen
            0x38 => 100, // Alt direito (AltGr)
            0x45 => 69,  // NumLock
            0x47 => 102, // Home
            0x48 => 103, // seta para cima
            0x49 => 104, // Page Up
            0x4B => 105, // seta para a esquerda
            0x4D => 106, // seta para a direita
            0x4F => 107, // End
            0x50 => 108, // seta para baixo
            0x51 => 109, // Page Down
            0x52 => 110, // Insert
            0x53 => 111, // Delete
            0x5B => 125, // Windows esquerda
            0x5C => 126, // Windows direita
            0x5D => 127, // menu
            0x20 => 113, // mudo
            0x2E => 114, // volume -
            0x30 => 115, // volume +
            0x22 => 164, // tocar/pausar
            0x24 => 166, // parar
            0x10 => 165, // faixa anterior
            0x19 => 163, // proxima faixa
            0x36 => 54,  // Shift direito (alguns teclados marcam como estendida)
            _ => 0,
        };
        if k != 0 {
            return Some(k);
        }
    }
    match sc {
        0x01..=0x58 => return Some(sc), // a maior parte: mesmo numero
        0x73 => return Some(89),        // ABNT2: tecla / ?
        0x7E => return Some(121),       // ABNT2: . do teclado numerico
        0x64..=0x6E => return Some(183 + (sc - 0x64)), // F13..F23
        _ => {}
    }
    // sem scancode (tecla gerada por programa): pelo codigo virtual
    let k = match vk {
        0x08 => 14, 0x09 => 15, 0x0D => 28, 0x1B => 1, 0x20 => 57,
        0x21 => 104, 0x22 => 109, 0x23 => 107, 0x24 => 102,
        0x25 => 105, 0x26 => 103, 0x27 => 106, 0x28 => 108,
        0x2D => 110, 0x2E => 111,
        0x30 => 11, 0x31..=0x39 => 2 + (vk - 0x31),
        0x70..=0x7B => if vk <= 0x79 { 59 + (vk - 0x70) } else { 87 + (vk - 0x7A) },
        0x10 | 0xA0 => 42, 0xA1 => 54, 0x11 | 0xA2 => 29, 0xA3 => 97, 0x12 | 0xA4 => 56, 0xA5 => 100,
        0x5B => 125, 0x5C => 126, 0x14 => 58,
        0x41..=0x5A => {
            const L: [u16; 26] = [30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44];
            L[(vk - 0x41) as usize]
        }
        _ => 0,
    };
    (k != 0).then_some(k)
}

#[cfg(test)]
mod key_tests {
    use super::evdev_key;

    #[test]
    fn teclas_comuns() {
        assert_eq!(evdev_key(0x41, 0x1E, false), Some(30)); // A
        assert_eq!(evdev_key(0x1B, 0x01, false), Some(1)); // Esc
        assert_eq!(evdev_key(0x26, 0x48, true), Some(103)); // seta para cima
        assert_eq!(evdev_key(0x68, 0x48, false), Some(72)); // 8 do teclado numerico
        assert_eq!(evdev_key(0xA5, 0x38, true), Some(100)); // AltGr
        assert_eq!(evdev_key(0x13, 0x45, false), Some(119)); // Pause
        assert_eq!(evdev_key(0x90, 0x45, true), Some(69)); // NumLock
        assert_eq!(evdev_key(0x7B, 0x58, false), Some(88)); // F12
        assert_eq!(evdev_key(0xC1, 0x73, false), Some(89)); // ABNT2 /
        assert_eq!(evdev_key(0x5A, 0, false), Some(44)); // Z sem scancode
        assert_eq!(evdev_key(0x7A, 0, false), Some(87)); // F11 sem scancode
        assert_eq!(evdev_key(0xFF, 0, false), None);
    }
}
