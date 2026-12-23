// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Contas dos monitores dos dois PCs (sem nada do sistema): onde o outro PC fica e para onde o
// cursor vai ao passar da borda. Iguais no Windows e no Linux.

#[derive(Clone, Copy, PartialEq)]
pub enum Side { Left, Right, Top, Bottom }

impl Side {
    pub fn id(self) -> u8 { match self { Side::Left => 0, Side::Right => 1, Side::Top => 2, Side::Bottom => 3 } }
    pub fn flip(self) -> Side { match self { Side::Left => Side::Right, Side::Right => Side::Left, Side::Top => Side::Bottom, Side::Bottom => Side::Top } }
    pub fn opposite_id(self) -> u8 { match self { Side::Left => 1, Side::Right => 0, Side::Top => 3, Side::Bottom => 2 } }
}

/// Retangulo [esq, topo, dir, baixo) (direita e baixo exclusivos).
#[derive(Clone, Copy)]
pub struct Rc { pub l: i32, pub t: i32, pub r: i32, pub b: i32 }

impl Rc {
    pub fn has(&self, x: i32, y: i32) -> bool { x >= self.l && x < self.r && y >= self.t && y < self.b }
    pub fn clamp(&self, x: i32, y: i32) -> (i32, i32) { (x.clamp(self.l, self.r - 1), y.clamp(self.t, self.b - 1)) }
    pub fn of(m: [i32; 4]) -> Rc { Rc { l: m[0], t: m[1], r: m[0] + m[2], b: m[1] + m[3] } }
}

pub fn bbox(list: &[[i32; 4]]) -> Rc {
    let mut b = Rc { l: i32::MAX, t: i32::MAX, r: i32::MIN, b: i32::MIN };
    for m in list {
        let r = Rc::of(*m);
        b = Rc { l: b.l.min(r.l), t: b.t.min(r.t), r: b.r.max(r.r), b: b.b.max(r.b) };
    }
    b
}

/// Arrumacao padrao: o bloco do outro PC encostado no lado escolhido, alinhado pelo topo/esquerda.
pub fn auto_layout(own: &[[i32; 4]], remote: &[[i32; 4]], side: Side) -> (i32, i32) {
    let (o, r) = (bbox(own), bbox(remote));
    match side {
        Side::Right => (o.r - r.l, o.t - r.t),
        Side::Left => (o.l - r.r, o.t - r.t),
        Side::Top => (o.l - r.l, o.t - r.b),
        Side::Bottom => (o.l - r.l, o.b - r.t),
    }
}

pub enum Route {
    Stay,
    Here(i32, i32),  // continua neste PC, neste ponto
    There(i32, i32), // vai para o outro PC, neste ponto (coordenadas dele)
}

/// A conta da passagem, sem tocar no Windows (para dar para testar).
/// own e remote nas coordenadas daqui; off = origem do outro PC nas coordenadas daqui.
pub fn route_in(own: &[Rc], remote: &[Rc], off: (i32, i32), p: (i32, i32), dx: i32, dy: i32) -> Route {
    let (ox, oy) = off;
    let q = (p.0 + dx, p.1 + dy);
    if own.iter().any(|r| r.has(q.0, q.1)) {
        return Route::Here(q.0, q.1);
    }
    if let Some(r) = remote.iter().find(|r| r.has(q.0, q.1)) {
        let (x, y) = r.clamp(q.0, q.1);
        return Route::There(x - ox, y - oy);
    }
    // Ciclo sem fim: so da a volta saindo pela ponta do conjunto inteiro (os monitores dos
    // dois PCs). Uma borda sem vizinho no meio do conjunto (monitores em alturas diferentes)
    // segura o cursor, como no Windows.
    let all: Vec<(Rc, bool)> = own.iter().map(|r| (*r, false)).chain(remote.iter().map(|r| (*r, true))).collect();
    let ab = Rc {
        l: all.iter().map(|(r, _)| r.l).min().unwrap_or(0),
        t: all.iter().map(|(r, _)| r.t).min().unwrap_or(0),
        r: all.iter().map(|(r, _)| r.r).max().unwrap_or(0),
        b: all.iter().map(|(r, _)| r.b).max().unwrap_or(0),
    };
    let to_box = |v: &[Rc]| bbox(&v.iter().map(|r| [r.l, r.t, r.r - r.l, r.b - r.t]).collect::<Vec<_>>());
    let (a, b) = (to_box(own), to_box(remote));
    let horizontal = ((a.l + a.r) - (b.l + b.r)).abs() >= ((a.t + a.b) - (b.t + b.b)).abs();
    let pick = |hit: Option<&(Rc, bool)>, x: i32, y: i32| -> Route {
        match hit {
            // dar a volta para o mesmo monitor seria so pular de um lado para o outro dele
            Some((r, false)) if r.has(p.0, p.1) => Route::Stay,
            Some((r, far)) => {
                let (x, y) = r.clamp(x, y);
                if *far { Route::There(x - ox, y - oy) } else { Route::Here(x, y) }
            }
            None => Route::Stay,
        }
    };
    if horizontal && dx != 0 && (q.0 < ab.l || q.0 >= ab.r) && (q.1 >= ab.t && q.1 < ab.b) {
        let y = p.1;
        let row = |r: &Rc| y >= r.t && y < r.b;
        let hit = if dx > 0 {
            all.iter().filter(|(r, _)| row(r)).min_by_key(|(r, _)| r.l)
        } else {
            all.iter().filter(|(r, _)| row(r)).max_by_key(|(r, _)| r.r)
        };
        return pick(hit, if dx > 0 { i32::MIN } else { i32::MAX }, y);
    }
    if !horizontal && dy != 0 && (q.1 < ab.t || q.1 >= ab.b) && (q.0 >= ab.l && q.0 < ab.r) {
        let x = p.0;
        let col = |r: &Rc| x >= r.l && x < r.r;
        let hit = if dy > 0 {
            all.iter().filter(|(r, _)| col(r)).min_by_key(|(r, _)| r.t)
        } else {
            all.iter().filter(|(r, _)| col(r)).max_by_key(|(r, _)| r.b)
        };
        return pick(hit, x, if dy > 0 { i32::MIN } else { i32::MAX });
    }
    Route::Stay
}

#[cfg(test)]
mod route_tests {
    use super::*;
    pub fn rc(l: i32, t: i32, w: i32, h: i32) -> Rc { Rc::of([l, t, w, h]) }
    pub fn there(r: Route) -> bool { matches!(r, Route::There(..)) }
    pub fn stay(r: Route) -> bool { matches!(r, Route::Stay) }

    // este PC: um 1920x1080; outro PC a direita, 1920x1080 lado a lado
    #[test]
    pub fn lado_a_lado() {
        let own = [rc(0, 0, 1920, 1080)];
        let rem = [rc(1920, 0, 1920, 1080)];
        let off = (1920, 0);
        assert!(there(route_in(&own, &rem, off, (1919, 500), 3, 0)));
        assert!(stay(route_in(&own, &rem, off, (500, 0), 2, -4)), "topo nao troca");
        assert!(stay(route_in(&own, &rem, off, (500, 1079), 2, 4)), "base nao troca");
        assert!(stay(route_in(&own, &rem, off, (1919, 0), 3, -3)), "canto de cima nao troca");
        // ciclo: saindo pela esquerda entra pela direita do outro PC
        assert!(matches!(route_in(&own, &rem, off, (0, 500), -3, 0), Route::There(1919, 500)));
    }

    // outro PC mais alto e mais acima (o caso do bug: parte de cima sem vizinho)
    #[test]
    pub fn alturas_diferentes() {
        let own = [rc(0, 0, 1920, 1080)];
        let rem = [rc(1920, -300, 2560, 1440)];
        let off = (1920, -300);
        // daqui, subir pelo topo nao troca
        assert!(stay(route_in(&own, &rem, off, (1800, 0), 3, -5)));
        // passando pela borda comum vai para o outro PC
        assert!(matches!(route_in(&own, &rem, off, (1919, 100), 3, 0), Route::There(2, 400)));
        // outro PC visto de la: este PC a esquerda, em y 300..1380
        let own2 = [rc(0, 0, 2560, 1440)];
        let rem2 = [rc(-1920, 300, 1920, 1080)];
        let off2 = (-1920, 300);
        assert!(stay(route_in(&own2, &rem2, off2, (0, 100), -3, 0)), "acima da borda comum segura");
        assert!(there(route_in(&own2, &rem2, off2, (0, 500), -3, 0)));
    }

    // dois monitores aqui em alturas diferentes + outro PC a direita
    #[test]
    pub fn monitores_desalinhados() {
        let own = [rc(0, 0, 1920, 1080), rc(1920, -200, 1920, 1080)];
        let rem = [rc(3840, -200, 1920, 1080)];
        let off = (3840, -200);
        // no 2o monitor, parte de cima (y < 0), indo para a esquerda: nao ha monitor la, segura
        assert!(stay(route_in(&own, &rem, off, (1920, -100), -3, 0)));
        // no 1o monitor, parte de baixo (y > 880), indo para a direita: segura
        assert!(stay(route_in(&own, &rem, off, (1919, 1000), 3, 0)));
        // entre os dois monitores deste PC, onde encostam: passa aqui mesmo
        assert!(matches!(route_in(&own, &rem, off, (1919, 500), 3, 0), Route::Here(1922, 500)));
        // borda direita do 2o monitor: vai para o outro PC
        assert!(there(route_in(&own, &rem, off, (3839, 0), 3, 0)));
        // ciclo pela esquerda, na altura do 1o monitor: so ha o outro PC se a altura bater
        assert!(there(route_in(&own, &rem, off, (0, 500), -3, 0)));
        assert!(stay(route_in(&own, &rem, off, (0, 1000), -3, 0)), "sem monitor do outro PC nessa altura");
    }
}

