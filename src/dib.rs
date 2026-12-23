// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Imagem da area de transferencia: pela rede ela vai como DIB (o formato do Windows). O Linux
// trabalha com pixels RGBA; aqui ficam as duas conversoes.

/// DIB (cabecalho BITMAPINFOHEADER/V4/V5 + pixels) -> (largura, altura, RGBA de cima para baixo).
/// So 24 e 32 bits sem compressao (ou com mascaras), que e o que o Windows poe ao copiar.
#[cfg_attr(windows, allow(dead_code))]
pub fn to_rgba(dib: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let u32_at = |i: usize| dib.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let hsize = u32_at(0)? as usize;
    if hsize < 40 || hsize > dib.len() {
        return None;
    }
    let w = u32_at(4)? as i32;
    let h = u32_at(8)? as i32;
    let bpp = dib.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))?;
    let comp = u32_at(16)?;
    if w <= 0 || h == 0 || w > 16384 || h.abs() > 16384 || !(bpp == 24 || bpp == 32) || !(comp == 0 || comp == 3) {
        return None;
    }
    let (w, top_down, hh) = (w as usize, h < 0, h.unsigned_abs() as usize);
    // BI_BITFIELDS com o cabecalho curto: 3 mascaras logo depois dele
    let mut off = hsize;
    if comp == 3 && hsize == 40 {
        off += 12;
    }
    let colors = u32_at(32)? as usize;
    off += colors.min(256) * 4;
    let stride = (w * bpp as usize / 8 + 3) & !3;
    let px = dib.get(off..off + stride * hh)?;
    let mut out = vec![0u8; w * hh * 4];
    let mut any_alpha = false;
    for y in 0..hh {
        let src = if top_down { y } else { hh - 1 - y };
        let row = &px[src * stride..];
        for x in 0..w {
            let o = (y * w + x) * 4;
            if bpp == 32 {
                let p = &row[x * 4..x * 4 + 4];
                out[o..o + 4].copy_from_slice(&[p[2], p[1], p[0], p[3]]);
                any_alpha |= p[3] != 0;
            } else {
                let p = &row[x * 3..x * 3 + 3];
                out[o..o + 4].copy_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
    }
    // muito programa do Windows deixa o alfa em zero: a imagem e opaca
    if bpp == 32 && !any_alpha {
        for a in out.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
    }
    Some((w, hh, out))
}

/// RGBA de cima para baixo -> DIB de 32 bits (BITMAPINFOHEADER, de baixo para cima, como o Windows usa).
#[cfg_attr(windows, allow(dead_code))]
pub fn from_rgba(w: usize, h: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let mut v = Vec::with_capacity(40 + w * h * 4);
    v.extend(40u32.to_le_bytes());
    v.extend((w as i32).to_le_bytes());
    v.extend((h as i32).to_le_bytes());
    v.extend(1u16.to_le_bytes()); // planos
    v.extend(32u16.to_le_bytes());
    v.extend(0u32.to_le_bytes()); // BI_RGB
    v.extend(((w * h * 4) as u32).to_le_bytes());
    v.extend([0u8; 16]); // resolucao e tabela de cores
    for y in (0..h).rev() {
        for x in 0..w {
            let p = &rgba[(y * w + x) * 4..];
            v.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta() {
        // 2x2: vermelho, verde / azul, branco meio transparente
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128];
        let dib = from_rgba(2, 2, &rgba).unwrap();
        assert_eq!(dib.len(), 40 + 16);
        let (w, h, back) = to_rgba(&dib).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(back, rgba);
    }

    #[test]
    fn dib_24_bits_de_baixo_para_cima() {
        // 1x2 em 24 bits: linha de baixo primeiro (azul), depois a de cima (vermelho); linhas com 4 bytes
        let mut d = Vec::new();
        d.extend(40u32.to_le_bytes());
        d.extend(1i32.to_le_bytes());
        d.extend(2i32.to_le_bytes());
        d.extend(1u16.to_le_bytes());
        d.extend(24u16.to_le_bytes());
        d.extend([0u8; 24]);
        d.extend([255, 0, 0, 0]); // BGR azul + enchimento
        d.extend([0, 0, 255, 0]); // BGR vermelho + enchimento
        let (w, h, px) = to_rgba(&d).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(px, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn alfa_zerado_vira_opaco() {
        let mut dib = from_rgba(1, 1, &[10, 20, 30, 0]).unwrap();
        let n = dib.len();
        dib[n - 1] = 0;
        assert_eq!(to_rgba(&dib).unwrap().2, vec![10, 20, 30, 255]);
        assert!(to_rgba(&dib[..30]).is_none(), "cabecalho cortado");
    }
}
