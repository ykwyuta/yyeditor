//! 工学の関数（誤差関数・ベッセル関数・基数の変換・ビット演算・単位の変換）。

use super::dist::gamma_pq;
use super::math::multiple;
use super::{n, n_or, need, s};
use crate::eval::Context;
use crate::func::snap15;
use crate::{Error, Val};

type R = Result<Val, Error>;
type N = Result<f64, Error>;

/// もと「分析ツール」の関数の数値の引数（真偽値は使えない）。
pub(super) fn strict(v: &[Val], i: usize, cx: &Context<'_>) -> N {
    if matches!(v.get(i), Some(Val::Bool(_))) {
        return Err(Error::Value);
    }
    n(v, i, cx)
}

// ---- 誤差関数 --------------------------------------------------------------------------

fn erf_of(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    gamma_pq(0.5, x * x).0.copysign(x)
}

fn erfc_of(x: f64) -> f64 {
    let (p, q) = if x == 0.0 {
        (0.0, 1.0)
    } else {
        gamma_pq(0.5, x * x)
    };
    if x < 0.0 { 1.0 + p } else { q }
}

/// `ERF(下限, [上限])`。
pub(super) fn erf(v: &[Val], cx: &Context<'_>) -> R {
    let a = strict(v, 0, cx)?;
    if v.len() < 2 {
        return Ok(Val::Num(erf_of(a)));
    }
    if matches!(v[1], Val::Empty) {
        return Err(Error::NA);
    }
    let b = strict(v, 1, cx)?;
    // 同じ側の端どうしは、小さい方（補誤差関数）の差にする
    Ok(Val::Num(if a > 0.5 && b > 0.5 {
        erfc_of(a) - erfc_of(b)
    } else if a < -0.5 && b < -0.5 {
        erfc_of(-b) - erfc_of(-a)
    } else {
        erf_of(b) - erf_of(a)
    }))
}

pub(super) fn erfc(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num(erfc_of(strict(v, 0, cx)?)))
}

// ---- ベッセル関数 ----------------------------------------------------------------------
//
// Excel の値は、0 次・1 次を有理式・多項式の近似（Abramowitz & Stegun 9.4・9.8、Hart）で求め、漸化式で
// 次数を上げたもの。真の値とは 8〜9 けた目から違う。`BESSELJ` の |x| >= 8 の係数は、もとの表と 2 か所違う
// （1 次では最大 2E-5 ほどずれる）。同じ値になるように、係数も Excel の値に合わせる。

fn poly(y: f64, c: &[f64]) -> f64 {
    c.iter().rev().fold(0.0, |a, k| a * y + k)
}

#[allow(clippy::approx_constant)] // Excel がこの桁数の値で計算している
const TWO_OVER_PI: f64 = 0.636_619_772;
const P0: [f64; 5] = [
    1.0,
    -0.109_862_862_7e-2,
    0.273_451_040_7e-4,
    -0.207_337_063_9e-5,
    0.209_388_721_1e-6,
];
const Q0: [f64; 5] = [
    -0.156_249_999_5e-1,
    0.143_048_876_5e-3,
    -0.691_114_765_1e-5,
    0.762_109_516_1e-6,
    -0.934_935_152e-7,
];
const P1: [f64; 5] = [
    1.0,
    0.183_105e-2,
    -0.351_639_649_6e-4,
    0.245_752_017_4e-5,
    -0.240_337_019e-6,
];
const Q1: [f64; 5] = [
    0.046_874_999_95,
    -0.200_269_087_3e-3,
    0.844_919_909_6e-5,
    -0.882_289_87e-6,
    0.105_787_412e-6,
];
/// `BESSELJ` での `P0`・`P1`。
const P0J: [f64; 5] = [1.0, -0.109_862_826_7e-2, P0[2], P0[3], P0[4]];
const P1J: [f64; 6] = [1.0, P1[1], P1[2], P1[2], P1[3], P1[4]];
/// π/4・3π/4（近似式の桁数）。
const PHASE: [f64; 2] = [0.785_398_164, 2.356_194_491];

/// `x >= 8` の J（`cos`）・Y（`sin`）。
fn far(x: f64, order: usize, p: &[f64], q: &[f64], first: bool) -> f64 {
    let z = 8.0 / x;
    let y = z * z;
    let t = x - PHASE[order];
    let (p, q) = (poly(y, p), poly(y, q));
    let w = if first {
        t.cos() * p - z * t.sin() * q
    } else {
        t.sin() * p + z * t.cos() * q
    };
    (TWO_OVER_PI / x).sqrt() * w
}

fn j0(x: f64) -> f64 {
    let a = x.abs();
    if a >= 8.0 {
        return far(a, 0, &P0J, &Q0, true);
    }
    let y = x * x;
    poly(
        y,
        &[
            57_568_490_574.0,
            -13_362_590_354.0,
            651_619_640.7,
            -11_214_424.18,
            77_392.330_17,
            -184.905_245_6,
        ],
    ) / poly(
        y,
        &[
            57_568_490_411.0,
            1_029_532_985.0,
            9_494_680.718,
            59_272.648_53,
            267.853_271_2,
            1.0,
        ],
    )
}

fn j1(x: f64) -> f64 {
    let a = x.abs();
    if a >= 8.0 {
        let r = far(a, 1, &P1J, &Q1, true);
        return if x < 0.0 { -r } else { r };
    }
    let y = x * x;
    x * poly(
        y,
        &[
            72_362_614_232.0,
            -7_895_059_235.0,
            242_396_853.1,
            -2_972_611.439,
            15_704.482_60,
            -30.160_366_06,
        ],
    ) / poly(
        y,
        &[
            144_725_228_442.0,
            2_300_535_178.0,
            18_583_304.74,
            99_447.433_94,
            376.999_139_7,
            1.0,
        ],
    )
}

fn y0(x: f64) -> f64 {
    if x >= 8.0 {
        return far(x, 0, &P0, &Q0, false);
    }
    let y = x * x;
    poly(
        y,
        &[
            -2_957_821_389.0,
            7_062_834_065.0,
            -512_359_803.6,
            10_879_881.29,
            -86_327.927_57,
            228.462_273_3,
        ],
    ) / poly(
        y,
        &[
            40_076_544_269.0,
            745_249_964.8,
            7_189_466.438,
            47_447.264_70,
            226.103_024_4,
            1.0,
        ],
    ) + TWO_OVER_PI * j0(x) * x.ln()
}

fn y1(x: f64) -> f64 {
    if x >= 8.0 {
        return far(x, 1, &P1, &Q1, false);
    }
    let y = x * x;
    x * poly(
        y,
        &[
            -0.490_060_494_3e13,
            0.127_527_439_0e13,
            -0.515_343_813_9e11,
            0.734_926_455_1e9,
            -0.423_792_272_6e7,
            0.851_193_793_5e4,
        ],
    ) / poly(
        y,
        &[
            0.249_958_057_0e14,
            0.424_441_966_4e12,
            0.373_365_036_7e10,
            0.224_590_400_2e8,
            0.102_042_605_0e6,
            0.354_963_288_5e3,
            1.0,
        ],
    ) + TWO_OVER_PI * (j1(x) * x.ln() - 1.0 / x)
}

fn i0(x: f64) -> f64 {
    let a = x.abs();
    if a < 3.75 {
        let y = (x / 3.75) * (x / 3.75);
        return poly(
            y,
            &[
                1.0,
                3.515_622_9,
                3.089_942_4,
                1.206_749_2,
                0.265_973_2,
                0.360_768e-1,
                0.458_13e-2,
            ],
        );
    }
    a.exp() / a.sqrt()
        * poly(
            3.75 / a,
            &[
                0.398_942_28,
                0.132_859_2e-1,
                0.225_319e-2,
                -0.157_565e-2,
                0.916_281e-2,
                -0.205_770_6e-1,
                0.263_553_7e-1,
                -0.164_763_3e-1,
                0.392_377e-2,
            ],
        )
}

fn i1(x: f64) -> f64 {
    let a = x.abs();
    let r = if a < 3.75 {
        let y = (x / 3.75) * (x / 3.75);
        a * poly(
            y,
            &[
                0.5,
                0.878_905_94,
                0.514_988_69,
                0.150_849_34,
                0.265_873_3e-1,
                0.301_532e-2,
                0.324_11e-3,
            ],
        )
    } else {
        a.exp() / a.sqrt()
            * poly(
                3.75 / a,
                &[
                    0.398_942_28,
                    -0.398_802_4e-1,
                    -0.362_018e-2,
                    0.163_801e-2,
                    -0.103_155_5e-1,
                    0.228_296_7e-1,
                    -0.289_531_2e-1,
                    0.178_765_4e-1,
                    -0.420_059e-2,
                ],
            )
    };
    if x < 0.0 { -r } else { r }
}

fn k0(x: f64) -> f64 {
    if x <= 2.0 {
        return -(x / 2.0).ln() * i0(x)
            + poly(
                x * x / 4.0,
                &[
                    -0.577_215_66,
                    0.422_784_20,
                    0.230_697_56,
                    0.348_859_0e-1,
                    0.262_698e-2,
                    0.107_50e-3,
                    0.74e-5,
                ],
            );
    }
    (-x).exp() / x.sqrt()
        * poly(
            2.0 / x,
            &[
                1.253_314_14,
                -0.783_235_8e-1,
                0.218_956_8e-1,
                -0.106_244_6e-1,
                0.587_872e-2,
                -0.251_540e-2,
                0.532_08e-3,
            ],
        )
}

fn k1(x: f64) -> f64 {
    if x <= 2.0 {
        return (x / 2.0).ln() * i1(x)
            + poly(
                x * x / 4.0,
                &[
                    1.0,
                    0.154_431_44,
                    -0.672_785_79,
                    -0.181_568_97,
                    -0.191_940_2e-1,
                    -0.110_404e-2,
                    -0.468_6e-4,
                ],
            ) / x;
    }
    (-x).exp() / x.sqrt()
        * poly(
            2.0 / x,
            &[
                1.253_314_14,
                0.234_986_19,
                -0.365_562_0e-1,
                0.150_426_8e-1,
                -0.780_353e-2,
                0.325_614e-2,
                -0.682_45e-3,
            ],
        )
}

/// 次数を 1 つずつ上げる（`sign` は 1 つ前の項の符号）。
fn raise(mut a: f64, mut b: f64, x: f64, n: usize, sign: f64) -> f64 {
    for j in 1..n {
        (a, b) = (b, sign * a + 2.0 * j as f64 / x * b);
    }
    b
}

/// 途中の値が大きくなりすぎたら縮める。
const BIG: f64 = 1e10;

fn bessel_j(x: f64, n: usize) -> f64 {
    let a = x.abs();
    let r = match n {
        0 => return j0(x),
        1 => return j1(x),
        _ if a == 0.0 => return 0.0,
        _ if a > n as f64 => raise(j0(a), j1(a), a, n, -1.0),
        _ => {
            // 大きい次数から下げて、全体の和で割る
            let (mut next, mut cur, mut sum, mut out) = (0.0, 1.0, 0.0, 0.0);
            let mut even = false;
            for j in (1..=2 * ((n + (40.0 * n as f64).sqrt() as usize) / 2)).rev() {
                (next, cur) = (cur, 2.0 * j as f64 / a * cur - next);
                if cur.abs() > BIG {
                    for v in [&mut next, &mut cur, &mut sum, &mut out] {
                        *v /= BIG;
                    }
                }
                if even {
                    sum += cur;
                }
                even = !even;
                if j == n {
                    out = next;
                }
            }
            out / (2.0 * sum - cur)
        }
    };
    if x < 0.0 && n % 2 == 1 { -r } else { r }
}

fn bessel_i(x: f64, n: usize) -> f64 {
    match n {
        0 => return i0(x),
        1 => return i1(x),
        _ if x == 0.0 => return 0.0,
        _ => {}
    }
    let t = 2.0 / x.abs();
    let (mut next, mut cur, mut out) = (0.0, 1.0, 0.0);
    for j in (1..=2 * (n + (40.0 * n as f64).sqrt() as usize)).rev() {
        (next, cur) = (cur, next + j as f64 * t * cur);
        if cur.abs() > BIG {
            for v in [&mut next, &mut cur, &mut out] {
                *v /= BIG;
            }
        }
        if j == n {
            out = next;
        }
    }
    let r = out * (i0(x) / cur);
    if x < 0.0 && n % 2 == 1 { -r } else { r }
}

/// 引数（次数は 0 以上の整数に切り捨てる）。
fn bessel(v: &[Val], cx: &Context<'_>, f: impl Fn(f64, usize) -> f64) -> R {
    let (x, k) = (strict(v, 0, cx)?, strict(v, 1, cx)?.trunc());
    need((0.0..=1e6).contains(&k))?;
    let r = f(x, k as usize);
    need(r.is_finite())?;
    Ok(Val::Num(r))
}

pub(super) fn besselj(v: &[Val], cx: &Context<'_>) -> R {
    bessel(v, cx, |x, k| {
        // 位相を求められない大きさ
        if x.abs() < 134_217_728.0 {
            bessel_j(x, k)
        } else {
            f64::NAN
        }
    })
}

pub(super) fn bessely(v: &[Val], cx: &Context<'_>) -> R {
    bessel(v, cx, |x, k| {
        if x <= 0.0 || x >= 134_217_728.0 {
            f64::NAN
        } else if k == 0 {
            y0(x)
        } else {
            raise(y0(x), y1(x), x, k, -1.0)
        }
    })
}

pub(super) fn besseli(v: &[Val], cx: &Context<'_>) -> R {
    bessel(v, cx, bessel_i)
}

pub(super) fn besselk(v: &[Val], cx: &Context<'_>) -> R {
    bessel(v, cx, |x, k| {
        if x <= 0.0 {
            f64::NAN
        } else if k == 0 {
            k0(x)
        } else {
            raise(k0(x), k1(x), x, k, 1.0)
        }
    })
}

// ---- 基数の変換 ------------------------------------------------------------------------

/// `radix` 進数の文字列（10 けたまで。最上位のビットが立った 10 けたは負の数）。
fn from_base(v: &[Val], radix: u32) -> Result<i64, Error> {
    if matches!(v[0], Val::Bool(_)) {
        return Err(Error::Value);
    }
    let t = s(v, 0)?;
    if t.is_empty() {
        return Ok(0);
    }
    need(t.len() <= 10 && t.bytes().all(|b| b.is_ascii_alphanumeric()))?;
    let x = i64::from_str_radix(&t, radix).map_err(|_| Error::Num)?;
    let size = i64::from(radix).pow(10);
    Ok(if x >= size / 2 { x - size } else { x })
}

/// `radix` 進数の文字列にする（`limit` は負の数の範囲）。
fn to_base(x: i64, radix: i64, limit: i64, v: &[Val], cx: &Context<'_>) -> R {
    need((-limit..limit).contains(&x))?;
    let given = matches!(v.get(1), Some(p) if !matches!(p, Val::Empty));
    let places = if given {
        let p = strict(v, 1, cx)?.trunc();
        need((1.0..=10.0).contains(&p))?;
        p as usize
    } else {
        0
    };
    let mut rest = if x < 0 { x + radix.pow(10) } else { x };
    let mut out = Vec::new();
    while rest > 0 || out.is_empty() {
        out.push(b"0123456789ABCDEF"[(rest % radix) as usize]);
        rest /= radix;
    }
    if x >= 0 && given {
        need(out.len() <= places)?;
        out.resize(places, b'0');
    }
    out.reverse();
    Ok(Val::text(&String::from_utf8_lossy(&out)))
}

/// 2・8・16 進数で表せる範囲。
const BIN: i64 = 1 << 9;
const OCT: i64 = 1 << 29;
const HEX: i64 = 1 << 39;

macro_rules! bases {
    ($($name:ident => $from:expr, $to:expr, $limit:expr;)*) => {$(
        pub(super) fn $name(v: &[Val], cx: &Context<'_>) -> R {
            to_base(from_base(v, $from)?, $to, $limit, v, cx)
        }
    )*};
}

bases! {
    bin2oct => 2, 8, OCT;
    bin2hex => 2, 16, HEX;
    oct2bin => 8, 2, BIN;
    oct2hex => 8, 16, HEX;
    hex2bin => 16, 2, BIN;
    hex2oct => 16, 8, OCT;
}

pub(super) fn bin2dec(v: &[Val], _: &Context<'_>) -> R {
    from_base(v, 2).map(|x| Val::Num(x as f64))
}

pub(super) fn oct2dec(v: &[Val], _: &Context<'_>) -> R {
    from_base(v, 8).map(|x| Val::Num(x as f64))
}

pub(super) fn hex2dec(v: &[Val], _: &Context<'_>) -> R {
    from_base(v, 16).map(|x| Val::Num(x as f64))
}

fn dec2(v: &[Val], cx: &Context<'_>, radix: i64, limit: i64) -> R {
    let x = strict(v, 0, cx)?.trunc();
    need(x.abs() <= 1e15)?;
    to_base(x as i64, radix, limit, v, cx)
}

pub(super) fn dec2bin(v: &[Val], cx: &Context<'_>) -> R {
    dec2(v, cx, 2, BIN)
}

pub(super) fn dec2oct(v: &[Val], cx: &Context<'_>) -> R {
    dec2(v, cx, 8, OCT)
}

pub(super) fn dec2hex(v: &[Val], cx: &Context<'_>) -> R {
    dec2(v, cx, 16, HEX)
}

// ---- ビット演算 ------------------------------------------------------------------------

/// 0 以上 2^48 未満の整数。
fn bits(v: &[Val], i: usize, cx: &Context<'_>) -> Result<u64, Error> {
    let x = n(v, i, cx)?;
    need((0.0..281_474_976_710_656.0).contains(&x) && x == x.trunc())?;
    Ok(x as u64)
}

pub(super) fn bitand(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num((bits(v, 0, cx)? & bits(v, 1, cx)?) as f64))
}

pub(super) fn bitor(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num((bits(v, 0, cx)? | bits(v, 1, cx)?) as f64))
}

pub(super) fn bitxor(v: &[Val], cx: &Context<'_>) -> R {
    Ok(Val::Num((bits(v, 0, cx)? ^ bits(v, 1, cx)?) as f64))
}

fn shift(v: &[Val], cx: &Context<'_>, left: bool) -> R {
    let x = bits(v, 0, cx)?;
    let k = n(v, 1, cx)?.trunc();
    need(k.abs() <= 53.0)?;
    let k = if left { k } else { -k } as i32;
    if k <= 0 {
        return Ok(Val::Num((x >> -k) as f64));
    }
    // Excel は 53 ビットのずらしだけ 0 を返す
    if k == 53 {
        return Ok(Val::Num(0.0));
    }
    let r = u128::from(x) << k;
    need(r < 1 << 48)?;
    Ok(Val::Num(r as f64))
}

pub(super) fn bitlshift(v: &[Val], cx: &Context<'_>) -> R {
    shift(v, cx, true)
}

pub(super) fn bitrshift(v: &[Val], cx: &Context<'_>) -> R {
    shift(v, cx, false)
}

// ---- 比べる・丸める --------------------------------------------------------------------

pub(super) fn delta(v: &[Val], cx: &Context<'_>) -> R {
    let b = if v.len() > 1 { strict(v, 1, cx)? } else { 0.0 };
    Ok(Val::Num(f64::from(u8::from(strict(v, 0, cx)? == b))))
}

pub(super) fn gestep(v: &[Val], cx: &Context<'_>) -> R {
    let b = if v.len() > 1 { strict(v, 1, cx)? } else { 0.0 };
    Ok(Val::Num(f64::from(u8::from(strict(v, 0, cx)? >= b))))
}

/// `CEILING.PRECISE`・`ISO.CEILING`（`up`）と `FLOOR.PRECISE`: 符号によらず同じ向きに丸める。
fn precise(v: &[Val], cx: &Context<'_>, up: bool) -> R {
    let x = n(v, 0, cx)?;
    let m = match v.get(1) {
        None | Some(Val::Empty) => 1.0,
        _ => n_or(v, 1, 1.0, cx)?.abs(),
    };
    Ok(Val::Num(if m == 0.0 { 0.0 } else { multiple(x, m, up) }))
}

pub(super) fn ceiling_precise(v: &[Val], cx: &Context<'_>) -> R {
    precise(v, cx, true)
}

pub(super) fn floor_precise(v: &[Val], cx: &Context<'_>) -> R {
    precise(v, cx, false)
}

// ---- 単位の変換 ------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dim {
    Mass,
    Length,
    Time,
    Pressure,
    Force,
    Energy,
    Power,
    Magnetism,
    Temperature,
    Volume,
    Area,
    Information,
    Speed,
}

/// 接頭辞の効き方。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prefix {
    /// 付けられない
    No,
    /// 何乗か
    Si(i32),
    /// 2 進の接頭辞も
    Binary,
}

const FOOT: f64 = 0.3048;
const INCH: f64 = 0.0254;
const YARD: f64 = 0.9144;
const MILE: f64 = 1609.344;
const NMI: f64 = 1852.0;
const PICAPT: f64 = INCH / 72.0;
const LIGHT_YEAR: f64 = 9.460_730_472_580_8e15;
const ACRE: f64 = 4_046.856_422_4;

/// 単位の表（名前・種類・基本の単位での大きさ・接頭辞）。
#[rustfmt::skip]
static UNITS: &[(&[&str], Dim, f64, Prefix)] = {
    use Dim::*;
    use Prefix::*;
    &[
        (&["g"], Mass, 1.0, Si(1)),
        (&["sg"], Mass, 14_593.902_937_206_363, No),
        (&["lbm"], Mass, 453.592_37, No),
        (&["u"], Mass, 1.660_538_782e-24, Si(1)),
        (&["ozm"], Mass, 28.349_523_125, No),
        (&["grain"], Mass, 0.064_798_91, No),
        (&["cwt", "shweight"], Mass, 45_359.237, No),
        (&["uk_cwt", "lcwt", "hweight"], Mass, 50_802.345_44, No),
        (&["stone"], Mass, 6_350.293_18, No),
        (&["ton"], Mass, 907_184.74, No),
        (&["uk_ton", "LTON", "brton"], Mass, 1_016_046.908_8, No),
        (&["m"], Length, 1.0, Si(1)),
        (&["mi"], Length, MILE, No),
        (&["Nmi"], Length, NMI, No),
        (&["in"], Length, INCH, No),
        (&["ft"], Length, FOOT, No),
        (&["yd"], Length, YARD, No),
        (&["ang"], Length, 1e-10, Si(1)),
        (&["ell"], Length, 1.143, No),
        (&["ly"], Length, LIGHT_YEAR, Si(1)),
        (&["parsec", "pc"], Length, 30_856_775_812_815_532.0, Si(1)),
        (&["Picapt", "Pica"], Length, PICAPT, No),
        (&["pica"], Length, INCH / 6.0, No),
        (&["survey_mi"], Length, 1_609.347_218_694_437_3, No),
        (&["yr"], Time, 31_557_600.0, No),
        (&["day", "d"], Time, 86_400.0, No),
        (&["hr"], Time, 3600.0, No),
        (&["mn", "min"], Time, 60.0, No),
        (&["sec", "s"], Time, 1.0, Si(1)),
        (&["Pa", "p"], Pressure, 1.0, Si(1)),
        (&["atm", "at"], Pressure, 101_325.0, Si(1)),
        (&["mmHg"], Pressure, 133.322, Si(1)),
        (&["psi"], Pressure, 6_894.757_293_168_362, No),
        (&["Torr"], Pressure, 133.322_368_421_052_63, No),
        (&["N"], Force, 1.0, Si(1)),
        (&["dyn", "dy"], Force, 1e-5, Si(1)),
        (&["lbf"], Force, 4.448_221_615_260_5, No),
        (&["pond"], Force, 0.009_806_65, Si(1)),
        (&["J"], Energy, 1.0, Si(1)),
        (&["e"], Energy, 1e-7, Si(1)),
        (&["c"], Energy, 4.184, Si(1)),
        (&["cal"], Energy, 4.1868, Si(1)),
        (&["eV", "ev"], Energy, 1.602_176_487e-19, Si(1)),
        (&["HPh", "hh"], Energy, 2_684_519.537_696_173, No),
        (&["Wh", "wh"], Energy, 3600.0, Si(1)),
        (&["flb"], Energy, 1.355_817_948_331_400_3, No),
        (&["BTU", "btu"], Energy, 1_055.055_852_62, No),
        (&["HP", "h"], Power, 745.699_871_582_270_2, No),
        (&["W", "w"], Power, 1.0, Si(1)),
        (&["PS"], Power, 735.498_75, No),
        (&["T"], Magnetism, 1.0, Si(1)),
        (&["ga"], Magnetism, 1e-4, Si(1)),
        (&["C", "cel"], Temperature, 1.0, No),
        (&["F", "fah"], Temperature, 1.0 / 1.8, No),
        (&["K", "kel"], Temperature, 1.0, Si(1)),
        (&["Rank"], Temperature, 1.0 / 1.8, No),
        (&["Reau"], Temperature, 1.25, No),
        (&["tsp"], Volume, 0.004_928_921_593_75, No),
        (&["tspm"], Volume, 0.005, No),
        (&["tbs"], Volume, 0.014_786_764_781_25, No),
        (&["oz"], Volume, 0.029_573_529_562_5, No),
        (&["cup"], Volume, 0.236_588_236_5, No),
        (&["pt", "us_pt"], Volume, 0.473_176_473, No),
        (&["uk_pt"], Volume, 0.568_261_25, No),
        (&["qt"], Volume, 0.946_352_946, No),
        (&["uk_qt"], Volume, 1.136_522_5, No),
        (&["gal"], Volume, 3.785_411_784, No),
        (&["uk_gal"], Volume, 4.546_09, No),
        (&["l", "L", "lt"], Volume, 1.0, Si(1)),
        (&["ang3", "ang^3"], Volume, 1e-27, Si(3)),
        (&["barrel"], Volume, 158.987_294_928, No),
        (&["bushel"], Volume, 35.239_070_166_88, No),
        (&["ft3", "ft^3"], Volume, 28.316_846_592, No),
        (&["in3", "in^3"], Volume, 0.016_387_064, No),
        (&["ly3", "ly^3"], Volume, 8.467_866_646_237_152e50, No),
        (&["m3", "m^3"], Volume, 1000.0, Si(3)),
        (&["mi3", "mi^3"], Volume, 4_168_181_825_440.579_6, No),
        (&["yd3", "yd^3"], Volume, 764.554_857_984, No),
        (&["Nmi3", "Nmi^3"], Volume, 6_352_182_208_000.0, No),
        (&["Picapt3", "Picapt^3", "Pica3", "Pica^3"], Volume, PICAPT * PICAPT * PICAPT * 1000.0, No),
        (&["GRT", "regton"], Volume, 2_831.684_659_2, No),
        (&["MTON"], Volume, 1_132.673_863_68, No),
        (&["uk_acre"], Area, ACRE, No),
        (&["us_acre"], Area, 4_046.872_609_874_252_2, No),
        (&["ang2", "ang^2"], Area, 1e-20, Si(2)),
        (&["ar"], Area, 100.0, Si(1)),
        (&["ft2", "ft^2"], Area, FOOT * FOOT, No),
        (&["ha"], Area, 10_000.0, No),
        (&["in2", "in^2"], Area, INCH * INCH, No),
        (&["ly2", "ly^2"], Area, 8.950_542_107_481_89e31, No),
        (&["m2", "m^2"], Area, 1.0, Si(2)),
        (&["Morgen"], Area, 2500.0, No),
        (&["mi2", "mi^2"], Area, 2_589_988.110_336, No),
        (&["Nmi2", "Nmi^2"], Area, 3_429_904.0, No),
        (&["Picapt2", "Picapt^2", "Pica2", "Pica^2"], Area, PICAPT * PICAPT, No),
        (&["yd2", "yd^2"], Area, YARD * YARD, No),
        (&["bit"], Information, 1.0, Binary),
        (&["byte"], Information, 8.0, Binary),
        (&["admkn"], Speed, 0.514_773_333_333_333_3, No),
        (&["kn"], Speed, NMI / 3600.0, No),
        (&["m/h", "m/hr"], Speed, 1.0 / 3600.0, Si(1)),
        (&["m/s", "m/sec"], Speed, 1.0, Si(1)),
        (&["mph"], Speed, 0.447_04, Si(1)),
    ]
};

#[rustfmt::skip]
static SI: &[(&str, i32)] = &[
    ("Y", 24), ("Z", 21), ("E", 18), ("P", 15), ("T", 12), ("G", 9), ("M", 6), ("k", 3), ("h", 2),
    ("da", 1), ("e", 1), ("d", -1), ("c", -2), ("m", -3), ("u", -6), ("n", -9), ("p", -12),
    ("f", -15), ("a", -18), ("z", -21), ("y", -24),
];

static BINARY: [&str; 8] = ["ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];

/// 単位。
struct Unit {
    name: &'static str,
    dim: Dim,
    size: f64,
}

/// 名前に合う単位（接頭辞のないものが先）。
fn units(name: &str) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut add = |prefix: &str, factor: &dyn Fn(Prefix) -> Option<f64>| {
        let Some(rest) = name.strip_prefix(prefix) else {
            return;
        };
        for &(names, dim, size, p) in UNITS {
            if names.contains(&rest)
                && let Some(k) = factor(p)
            {
                out.push(Unit {
                    name: names[0],
                    dim,
                    size: size * k,
                });
            }
        }
    };
    add("", &|_| Some(1.0));
    for (i, b) in BINARY.iter().enumerate() {
        add(b, &|p| {
            (p == Prefix::Binary).then(|| 1024f64.powi(i as i32 + 1))
        });
    }
    for &(si, e) in SI {
        add(si, &|p| match p {
            Prefix::No => None,
            Prefix::Si(k) => Some(10f64.powi(e * k)),
            Prefix::Binary => Some(10f64.powi(e)),
        });
    }
    out
}

/// 温度の 0 の位置（その単位での絶対零度）。
fn absolute_zero(unit: &str) -> f64 {
    match unit {
        "C" => -273.15,
        "F" => -459.67,
        "Reau" => -218.52,
        _ => 0.0,
    }
}

/// `CONVERT(数値, 変換前の単位, 変換後の単位)`。
pub(super) fn convert(v: &[Val], cx: &Context<'_>) -> R {
    let x = strict(v, 0, cx)?;
    let (from, to) = (units(&s(v, 1)?), units(&s(v, 2)?));
    let (a, b) = from
        .iter()
        .find_map(|a| to.iter().find(|b| a.dim == b.dim).map(|b| (a, b)))
        .ok_or(Error::NA)?;
    if a.name == b.name && a.size == b.size {
        return Ok(Val::Num(x));
    }
    Ok(Val::Num(if a.dim == Dim::Temperature {
        let kelvin = (x - absolute_zero(a.name)) * a.size;
        snap15(kelvin / b.size + absolute_zero(b.name))
    } else {
        x * a.size / b.size
    }))
}
