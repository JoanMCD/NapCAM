//! Recording: H.264/H.265 are first written as fragmented MP4 (`*.mp4.part`, crash safe:
//! each GOP is a self-contained fragment). When the recording ends, the file is rewritten as
//! a regular MP4 (moov with complete sample tables + one mdat), which every player opens.
//! Leftover `.part` files (crash, power loss) are converted on the next start.
//! JPEG sources are written as plain concatenated MJPEG.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
    Jpeg,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::H265 => "H.265",
            VideoCodec::Jpeg => "MJPEG",
        }
    }
}

// ---------------------------------------------------------------- box helpers

fn bx(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    v.extend_from_slice(typ);
    v.extend_from_slice(body);
    v
}

fn fullbox(typ: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.push(version);
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    bx(typ, &b)
}

fn u16b(v: u16) -> [u8; 2] {
    v.to_be_bytes()
}
fn u32b(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn matrix_bytes() -> Vec<u8> {
    MATRIX.iter().flat_map(|m| m.to_be_bytes()).collect()
}

/// Split an Annex B byte stream into NAL units (without start codes).
pub fn annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    let n = data.len();
    let mut start: Option<usize> = None;
    while i + 2 < n {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if let Some(s) = start {
                let mut e = i;
                while e > s && data[e - 1] == 0 {
                    e -= 1;
                }
                if e > s {
                    out.push(&data[s..e]);
                }
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    match start {
        Some(s) if s < n => out.push(&data[s..]),
        None if !data.is_empty() => out.push(data), // no start code: treat as one NAL
        _ => {}
    }
    out
}

fn annexb_to_lengths(data: &[u8], codec: VideoCodec) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for nal in annexb_nals(data) {
        if nal.is_empty() {
            continue;
        }
        let skip = match codec {
            // SPS, PPS, AUD live in the sample entry / are not needed.
            VideoCodec::H264 => matches!(nal[0] & 0x1f, 7 | 8 | 9),
            VideoCodec::H265 => matches!((nal[0] >> 1) & 0x3f, 32 | 33 | 34 | 35),
            VideoCodec::Jpeg => false,
        };
        if skip {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

// ---------------------------------------------------------------- MP4

struct Sample {
    data: Vec<u8>,
    ts: i64,
    key: bool,
}

pub struct Mp4Recorder {
    file: BufWriter<File>,
    pub path: PathBuf,
    codec: VideoCodec,
    seq: u32,
    decode_time: u64,
    pending: Vec<Sample>,
    last_duration: u32,
    pub bytes: u64,
}

impl Mp4Recorder {
    /// `sample_entry` is a complete `avc1`/`hvc1` box (built by retina).
    pub fn create(path: &Path, codec: VideoCodec, sample_entry: &[u8], width: u32, height: u32) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = BufWriter::with_capacity(1 << 20, File::create(part_path(path))?);
        let timescale: u32 = 90_000;

        // ftyp
        let mut ftyp = Vec::new();
        ftyp.extend_from_slice(b"isom");
        ftyp.extend_from_slice(&u32b(0x200));
        for b in [b"isom", b"iso6", b"mp41"] {
            ftyp.extend_from_slice(b);
        }
        let ftyp = bx(b"ftyp", &ftyp);

        // mvhd
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&u32b(0)); // creation
        mvhd.extend_from_slice(&u32b(0)); // modification
        mvhd.extend_from_slice(&u32b(1000)); // timescale
        mvhd.extend_from_slice(&u32b(0)); // duration
        mvhd.extend_from_slice(&u32b(0x0001_0000)); // rate
        mvhd.extend_from_slice(&u16b(0x0100)); // volume
        mvhd.extend_from_slice(&[0u8; 10]);
        mvhd.extend_from_slice(&matrix_bytes());
        mvhd.extend_from_slice(&[0u8; 24]);
        mvhd.extend_from_slice(&u32b(2)); // next track id
        let mvhd = fullbox(b"mvhd", 0, 0, &mvhd);

        // tkhd
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(1)); // track id
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0)); // duration
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&u16b(0)); // layer
        tkhd.extend_from_slice(&u16b(0)); // alt group
        tkhd.extend_from_slice(&u16b(0)); // volume
        tkhd.extend_from_slice(&u16b(0));
        tkhd.extend_from_slice(&matrix_bytes());
        tkhd.extend_from_slice(&u32b(width << 16));
        tkhd.extend_from_slice(&u32b(height << 16));
        let tkhd = fullbox(b"tkhd", 0, 3, &tkhd);

        // mdhd
        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(timescale));
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u16b(0x55c4)); // 'und'
        mdhd.extend_from_slice(&u16b(0));
        let mdhd = fullbox(b"mdhd", 0, 0, &mdhd);

        let mut hdlr = Vec::new();
        hdlr.extend_from_slice(&u32b(0));
        hdlr.extend_from_slice(b"vide");
        hdlr.extend_from_slice(&[0u8; 12]);
        hdlr.extend_from_slice(b"VideoHandler\0");
        let hdlr = fullbox(b"hdlr", 0, 0, &hdlr);

        let vmhd = fullbox(b"vmhd", 0, 1, &[0u8; 8]);
        let url = fullbox(b"url ", 0, 1, &[]);
        let mut dref = u32b(1).to_vec();
        dref.extend_from_slice(&url);
        let dinf = bx(b"dinf", &fullbox(b"dref", 0, 0, &dref));

        let mut stsd = u32b(1).to_vec();
        stsd.extend_from_slice(sample_entry);
        let stsd = fullbox(b"stsd", 0, 0, &stsd);
        let stts = fullbox(b"stts", 0, 0, &u32b(0));
        let stsc = fullbox(b"stsc", 0, 0, &u32b(0));
        let mut stsz_b = u32b(0).to_vec();
        stsz_b.extend_from_slice(&u32b(0));
        let stsz = fullbox(b"stsz", 0, 0, &stsz_b);
        let stco = fullbox(b"stco", 0, 0, &u32b(0));
        let stbl = bx(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());
        let minf = bx(b"minf", &[vmhd, dinf, stbl].concat());
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
        let trak = bx(b"trak", &[tkhd, mdia].concat());

        let mut trex = Vec::new();
        trex.extend_from_slice(&u32b(1)); // track id
        trex.extend_from_slice(&u32b(1)); // sample description index
        trex.extend_from_slice(&u32b(0));
        trex.extend_from_slice(&u32b(0));
        trex.extend_from_slice(&u32b(0));
        let mvex = bx(b"mvex", &fullbox(b"trex", 0, 0, &trex));
        let moov = bx(b"moov", &[mvhd, trak, mvex].concat());

        file.write_all(&ftyp)?;
        file.write_all(&moov)?;
        file.flush()?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
            codec,
            seq: 0,
            decode_time: 0,
            pending: Vec::new(),
            last_duration: 3600,
            bytes: (ftyp.len() + moov.len()) as u64,
        })
    }

    /// Push one access unit (Annex B). Fragments are written at every key frame.
    pub fn push(&mut self, annexb: &[u8], ts: i64, key: bool) -> std::io::Result<()> {
        if key && !self.pending.is_empty() {
            self.flush_fragment(Some(ts))?;
        }
        if self.pending.is_empty() && !key {
            return Ok(()); // start with a key frame
        }
        let data = annexb_to_lengths(annexb, self.codec);
        if data.is_empty() {
            return Ok(());
        }
        self.pending.push(Sample { data, ts, key });
        // Avoid huge fragments with very long GOPs.
        if self.pending.len() >= 600 {
            self.flush_fragment(None)?;
        }
        Ok(())
    }

    fn flush_fragment(&mut self, next_ts: Option<i64>) -> std::io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let n = self.pending.len();
        let mut durations = Vec::with_capacity(n);
        for i in 0..n {
            let next = if i + 1 < n { Some(self.pending[i + 1].ts) } else { next_ts };
            let d = match next {
                Some(t) => t - self.pending[i].ts,
                None => self.last_duration as i64,
            };
            let d = if d <= 0 || d > 90_000 * 10 { self.last_duration as i64 } else { d };
            durations.push(d as u32);
            self.last_duration = d as u32;
        }
        self.seq += 1;

        let mfhd = fullbox(b"mfhd", 0, 0, &u32b(self.seq));
        let tfhd = fullbox(b"tfhd", 0, 0x020000, &u32b(1));
        let tfdt = fullbox(b"tfdt", 1, 0, &self.decode_time.to_be_bytes());

        let trun_flags = 0x000001 | 0x000100 | 0x000200 | 0x000400;
        let trun_body_len = 4 + 4 + n * 12;
        let trun_len = 12 + trun_body_len;
        let traf_len = 8 + tfhd.len() + tfdt.len() + trun_len;
        let moof_len = 8 + mfhd.len() + traf_len;
        let data_offset = (moof_len + 8) as i32;

        let mut trun = Vec::with_capacity(trun_body_len);
        trun.extend_from_slice(&u32b(n as u32));
        trun.extend_from_slice(&data_offset.to_be_bytes());
        let mut mdat_len = 0usize;
        for (s, d) in self.pending.iter().zip(&durations) {
            trun.extend_from_slice(&u32b(*d));
            trun.extend_from_slice(&u32b(s.data.len() as u32));
            let flags: u32 = if s.key { 0x0200_0000 } else { 0x0101_0000 };
            trun.extend_from_slice(&u32b(flags));
            mdat_len += s.data.len();
        }
        let trun = fullbox(b"trun", 0, trun_flags, &trun);
        let traf = bx(b"traf", &[tfhd, tfdt, trun].concat());
        let moof = bx(b"moof", &[mfhd, traf].concat());
        debug_assert_eq!(moof.len(), moof_len);

        self.file.write_all(&moof)?;
        self.file.write_all(&u32b((mdat_len + 8) as u32))?;
        self.file.write_all(b"mdat")?;
        for s in &self.pending {
            self.file.write_all(&s.data)?;
        }
        self.file.flush()?;
        self.bytes += (moof.len() + 8 + mdat_len) as u64;
        self.decode_time += durations.iter().map(|d| *d as u64).sum::<u64>();
        self.pending.clear();
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<PathBuf> {
        self.flush_fragment(None)?;
        self.file.flush()?;
        let path = self.path.clone();
        drop(self);
        finalize_mp4(&part_path(&path), &path)?;
        Ok(path)
    }
}

/// The file that is written while recording.
pub fn part_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

fn be32(b: &[u8], p: usize) -> u32 {
    u32::from_be_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}

/// Child boxes of a container body: (type, absolute start of body, end).
fn children(b: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut p = start;
    while p + 8 <= end {
        let mut size = be32(b, p) as usize;
        let typ = [b[p + 4], b[p + 5], b[p + 6], b[p + 7]];
        let mut hdr = 8;
        if size == 1 && p + 16 <= end {
            size = u64::from_be_bytes(b[p + 8..p + 16].try_into().unwrap()) as usize;
            hdr = 16;
        }
        if size == 0 {
            size = end - p;
        }
        if size < hdr || p + size > end {
            break; // truncated (recording interrupted)
        }
        out.push((typ, p + hdr, p + size));
        p += size;
    }
    out
}

fn find<'a>(list: &'a [([u8; 4], usize, usize)], typ: &[u8; 4]) -> Option<&'a ([u8; 4], usize, usize)> {
    list.iter().find(|c| &c.0 == typ)
}

/// Rewrite a fragmented recording (`part`) as a regular MP4 (`out`). Returns false (and
/// removes `part`) when it holds no pictures.
pub fn finalize_mp4(part: &Path, out: &Path) -> std::io::Result<bool> {
    let data = std::fs::read(part)?;
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let top = children(&data, 0, data.len());
    let moov = find(&top, b"moov").ok_or_else(|| bad("no moov"))?;
    let mv = children(&data, moov.1, moov.2);
    let trak = find(&mv, b"trak").ok_or_else(|| bad("no trak"))?;
    let tk = children(&data, trak.1, trak.2);
    let tkhd = find(&tk, b"tkhd").ok_or_else(|| bad("no tkhd"))?;
    let (width, height) = (be32(&data, tkhd.2 - 8), be32(&data, tkhd.2 - 4));
    let mdia = find(&tk, b"mdia").ok_or_else(|| bad("no mdia"))?;
    let md = children(&data, mdia.1, mdia.2);
    let minf = find(&md, b"minf").ok_or_else(|| bad("no minf"))?;
    let mi = children(&data, minf.1, minf.2);
    let stbl = find(&mi, b"stbl").ok_or_else(|| bad("no stbl"))?;
    let st = children(&data, stbl.1, stbl.2);
    let stsd = find(&st, b"stsd").ok_or_else(|| bad("no stsd"))?;
    let stsd_box = fix_stsd(&data[stsd.1 - 8..stsd.2], width >> 16, height >> 16);
    let is_hevc = data[stsd.1..stsd.2].windows(4).any(|w| w == b"hvc1" || w == b"hev1");

    // Samples of all complete fragments: (offset, size, duration, sync)
    let mut samples: Vec<(u64, u32, u32, bool)> = Vec::new();
    for (typ, body, end) in &top {
        if typ != b"moof" {
            continue;
        }
        let moof_start = body - 8;
        let traf = match find(&children(&data, *body, *end), b"traf") {
            Some(t) => *t,
            None => continue,
        };
        let tr = children(&data, traf.1, traf.2);
        let Some(trun) = find(&tr, b"trun") else { continue };
        let flags = be32(&data, trun.1) & 0x00ff_ffff;
        let n = be32(&data, trun.1 + 4) as usize;
        let mut p = trun.1 + 8;
        let mut offset = moof_start as u64;
        if flags & 0x1 != 0 {
            offset = (offset as i64 + be32(&data, p) as i32 as i64) as u64;
            p += 4;
        }
        if flags & 0x4 != 0 {
            p += 4;
        }
        let mut frag = Vec::with_capacity(n);
        for _ in 0..n {
            let mut dur = 3600;
            let mut size = 0;
            let mut sflags = 0x0101_0000;
            if flags & 0x100 != 0 {
                dur = be32(&data, p);
                p += 4;
            }
            if flags & 0x200 != 0 {
                size = be32(&data, p);
                p += 4;
            }
            if flags & 0x400 != 0 {
                sflags = be32(&data, p);
                p += 4;
            }
            if flags & 0x800 != 0 {
                p += 4;
            }
            frag.push((offset, size, dur, sflags & 0x0001_0000 == 0));
            offset += size as u64;
        }
        // Only fragments whose data is completely in the file.
        if offset <= data.len() as u64 {
            samples.extend(frag);
        }
    }
    if samples.is_empty() {
        let _ = std::fs::remove_file(part);
        return Ok(false);
    }

    let n = samples.len() as u32;
    let total: u64 = samples.iter().map(|s| s.2 as u64).sum();
    let ms = total * 1000 / 90_000;

    let mut stts_entries: Vec<(u32, u32)> = Vec::new();
    for s in &samples {
        match stts_entries.last_mut() {
            Some((c, d)) if *d == s.2 => *c += 1,
            _ => stts_entries.push((1, s.2)),
        }
    }
    let mut stts = u32b(stts_entries.len() as u32).to_vec();
    for (c, d) in &stts_entries {
        stts.extend_from_slice(&u32b(*c));
        stts.extend_from_slice(&u32b(*d));
    }
    let syncs: Vec<u32> = samples.iter().enumerate().filter(|(_, s)| s.3).map(|(i, _)| i as u32 + 1).collect();
    let mut stss = u32b(syncs.len() as u32).to_vec();
    for k in &syncs {
        stss.extend_from_slice(&u32b(*k));
    }
    let mut stsz = u32b(0).to_vec();
    stsz.extend_from_slice(&u32b(n));
    for s in &samples {
        stsz.extend_from_slice(&u32b(s.1));
    }
    let mut stsc = u32b(1).to_vec();
    stsc.extend_from_slice(&u32b(1));
    stsc.extend_from_slice(&u32b(n));
    stsc.extend_from_slice(&u32b(1));
    let data_len: u64 = samples.iter().map(|s| s.1 as u64).sum();

    let build_moov = |chunk_offset: u64| -> Vec<u8> {
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&u32b(0));
        mvhd.extend_from_slice(&u32b(0));
        mvhd.extend_from_slice(&u32b(1000));
        mvhd.extend_from_slice(&u32b(ms as u32));
        mvhd.extend_from_slice(&u32b(0x0001_0000));
        mvhd.extend_from_slice(&u16b(0x0100));
        mvhd.extend_from_slice(&[0u8; 10]);
        mvhd.extend_from_slice(&matrix_bytes());
        mvhd.extend_from_slice(&[0u8; 24]);
        mvhd.extend_from_slice(&u32b(2));
        let mvhd = fullbox(b"mvhd", 0, 0, &mvhd);
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(1));
        tkhd.extend_from_slice(&u32b(0));
        tkhd.extend_from_slice(&u32b(ms as u32));
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&[0u8; 8]); // layer, alternate group, volume, reserved
        tkhd.extend_from_slice(&matrix_bytes());
        tkhd.extend_from_slice(&u32b(width));
        tkhd.extend_from_slice(&u32b(height));
        let tkhd = fullbox(b"tkhd", 0, 3, &tkhd);
        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(0));
        mdhd.extend_from_slice(&u32b(90_000));
        mdhd.extend_from_slice(&u32b(total.min(u32::MAX as u64) as u32));
        mdhd.extend_from_slice(&u16b(0x55c4));
        mdhd.extend_from_slice(&u16b(0));
        let mdhd = fullbox(b"mdhd", 0, 0, &mdhd);
        let mut hdlr = Vec::new();
        hdlr.extend_from_slice(&u32b(0));
        hdlr.extend_from_slice(b"vide");
        hdlr.extend_from_slice(&[0u8; 12]);
        hdlr.extend_from_slice(b"VideoHandler\0");
        let hdlr = fullbox(b"hdlr", 0, 0, &hdlr);
        let vmhd = fullbox(b"vmhd", 0, 1, &[0u8; 8]);
        let mut dref = u32b(1).to_vec();
        dref.extend_from_slice(&fullbox(b"url ", 0, 1, &[]));
        let dinf = bx(b"dinf", &fullbox(b"dref", 0, 0, &dref));
        let mut co64 = u32b(1).to_vec();
        co64.extend_from_slice(&chunk_offset.to_be_bytes());
        let stbl = bx(
            b"stbl",
            &[
                stsd_box.clone(),
                fullbox(b"stts", 0, 0, &stts),
                fullbox(b"stss", 0, 0, &stss),
                fullbox(b"stsc", 0, 0, &stsc),
                fullbox(b"stsz", 0, 0, &stsz),
                fullbox(b"co64", 0, 0, &co64),
            ]
            .concat(),
        );
        let minf = bx(b"minf", &[vmhd, dinf, stbl].concat());
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
        let trak = bx(b"trak", &[tkhd, mdia].concat());
        bx(b"moov", &[mvhd, trak].concat())
    };

    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(b"isom");
    ftyp.extend_from_slice(&u32b(0x200));
    for b in [b"isom", b"iso2", if is_hevc { b"hvc1" } else { b"avc1" }, b"mp41"] {
        ftyp.extend_from_slice(b);
    }
    let ftyp = bx(b"ftyp", &ftyp);
    let moov_len = build_moov(0).len() as u64;
    let mdat_hdr = 16u64; // 64-bit size header
    let chunk_offset = ftyp.len() as u64 + moov_len + mdat_hdr;
    let moov = build_moov(chunk_offset);

    let tmp = {
        let mut s = out.as_os_str().to_os_string();
        s.push(".tmp");
        PathBuf::from(s)
    };
    {
        let mut f = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
        f.write_all(&ftyp)?;
        f.write_all(&moov)?;
        f.write_all(&u32b(1))?;
        f.write_all(b"mdat")?;
        f.write_all(&(data_len + mdat_hdr).to_be_bytes())?;
        for s in &samples {
            let a = s.0 as usize;
            f.write_all(&data[a..a + s.1 as usize])?;
        }
        f.flush()?;
    }
    std::fs::rename(&tmp, out)?;
    let _ = std::fs::remove_file(part);
    Ok(true)
}

/// Make all recordings in a folder playable: `.part` leftovers and fragmented MP4s of older
/// NapCam versions become regular MP4s, empty ones are removed.
pub fn repair_folder(folder: &str) -> usize {
    recover_parts(folder);
    let Ok(rd) = std::fs::read_dir(folder) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map(|x| x != "mp4").unwrap_or(true) {
            continue;
        }
        // Fragmented = the moov box contains "mvex" (read just the beginning).
        let head = {
            use std::io::Read;
            let mut buf = vec![0u8; 4096];
            match File::open(&p).and_then(|mut f| f.read(&mut buf)) {
                Ok(k) => buf[..k].to_vec(),
                Err(_) => continue,
            }
        };
        if !head.windows(4).any(|w| w == b"mvex") {
            continue;
        }
        let part = part_path(&p);
        if std::fs::rename(&p, &part).is_ok() {
            match finalize_mp4(&part, &p) {
                Ok(_) => n += 1,
                Err(err) => {
                    log::warn!("repair {}: {err}", p.display());
                    let _ = std::fs::rename(&part, &p);
                }
            }
        }
    }
    n
}

/// Read a regular MP4 the way a player does (avcC + sample tables) and return the parameter
/// sets and all samples converted back to Annex B. Used by `--check-recording`.
pub fn read_regular_mp4(path: &Path) -> Result<(u32, u32, Vec<Vec<u8>>), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let top = children(&data, 0, data.len());
    let names: Vec<String> = top.iter().map(|t| String::from_utf8_lossy(&t.0).into_owned()).collect();
    let moov = find(&top, b"moov").ok_or("kein moov")?;
    let path_to = |list: Vec<([u8; 4], usize, usize)>, t: &[u8; 4]| -> Result<Vec<([u8; 4], usize, usize)>, String> {
        let b = find(&list, t).ok_or(format!("kein {}", String::from_utf8_lossy(t)))?;
        Ok(children(&data, b.1, b.2))
    };
    let mv = children(&data, moov.1, moov.2);
    let trak = path_to(mv, b"trak")?;
    let mdia = path_to(trak, b"mdia")?;
    let minf = path_to(mdia, b"minf")?;
    let stbl = path_to(minf, b"stbl")?;
    let stsd = find(&stbl, b"stsd").ok_or("kein stsd")?;
    let entry = &data[stsd.1 + 8..stsd.2];
    let (w, h) = (u16::from_be_bytes([entry[32], entry[33]]) as u32, u16::from_be_bytes([entry[34], entry[35]]) as u32);
    let cfg = &entry[8 + 78..];
    if &cfg[4..8] != b"avcC" {
        return Err(format!("Box-Folge {names:?}, kein avcC"));
    }
    let c = &cfg[8..];
    if c[0] != 1 {
        return Err("avcC: falsche Version".into());
    }
    let sl = u16::from_be_bytes([c[6], c[7]]) as usize;
    let sps = &c[8..8 + sl];
    let pl = u16::from_be_bytes([c[9 + sl], c[10 + sl]]) as usize;
    let pps = &c[11 + sl..11 + sl + pl];
    let stsz = find(&stbl, b"stsz").ok_or("kein stsz")?;
    let n = be32(&data, stsz.1 + 8) as usize;
    let sizes: Vec<usize> = (0..n).map(|i| be32(&data, stsz.1 + 12 + i * 4) as usize).collect();
    let off = if let Some(co) = find(&stbl, b"co64") {
        u64::from_be_bytes(data[co.1 + 8..co.1 + 16].try_into().unwrap()) as usize
    } else {
        let co = find(&stbl, b"stco").ok_or("kein stco/co64")?;
        be32(&data, co.1 + 8) as usize
    };
    let mut frames = Vec::new();
    let mut p = off;
    for (k, sz) in sizes.iter().enumerate() {
        let s = &data[p..p + sz];
        p += sz;
        let mut annexb = Vec::new();
        if k == 0 {
            for x in [sps, pps] {
                annexb.extend_from_slice(&[0, 0, 0, 1]);
                annexb.extend_from_slice(x);
            }
        }
        let mut q = 0;
        while q + 4 <= s.len() {
            let l = be32(s, q) as usize;
            annexb.extend_from_slice(&[0, 0, 0, 1]);
            annexb.extend_from_slice(&s[q + 4..q + 4 + l]);
            q += 4 + l;
        }
        frames.push(annexb);
    }
    Ok((w, h, frames))
}

/// Convert recordings left as `.part` (program ended unexpectedly).
pub fn recover_parts(folder: &str) {
    let Ok(rd) = std::fs::read_dir(folder) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(final_name) = name.strip_suffix(".part") {
            if final_name.ends_with(".mp4") {
                let out = p.with_file_name(final_name);
                if let Err(err) = finalize_mp4(&p, &out) {
                    log::warn!("recover {}: {err}", p.display());
                }
            }
        }
    }
}


// ---------------------------------------------------------------- MJPEG

pub struct MjpegRecorder {
    file: BufWriter<File>,
    pub path: PathBuf,
    pub bytes: u64,
}

impl MjpegRecorder {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(Self { file: BufWriter::with_capacity(1 << 20, File::create(path)?), path: path.to_path_buf(), bytes: 0 })
    }
    pub fn push(&mut self, jpeg: &[u8]) -> std::io::Result<()> {
        self.file.write_all(jpeg)?;
        self.bytes += jpeg.len() as u64;
        Ok(())
    }
    pub fn finish(mut self) -> std::io::Result<PathBuf> {
        self.file.flush()?;
        Ok(self.path)
    }
}

pub enum Recorder {
    Mp4(Mp4Recorder),
    Mjpeg(MjpegRecorder),
}

impl Recorder {
    pub fn path(&self) -> &Path {
        match self {
            Recorder::Mp4(r) => &r.path,
            Recorder::Mjpeg(r) => &r.path,
        }
    }
    pub fn finish(self) -> std::io::Result<PathBuf> {
        match self {
            Recorder::Mp4(r) => r.finish(),
            Recorder::Mjpeg(r) => r.finish(),
        }
    }
}

/// `<folder>/<prefix>_YYYY-MM-DD_HH-MM-SS.<ext>`
pub fn record_path(folder: &str, prefix: &str, ext: &str) -> PathBuf {
    let now = chrono::Local::now();
    Path::new(folder).join(format!("{}_{}.{}", prefix, now.format("%Y-%m-%d_%H-%M-%S"), ext))
}


// ---------------------------------------------------------------- sample entries

/// NAL payload without emulation-prevention bytes (00 00 03 -> 00 00).
fn rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// AVCDecoderConfigurationRecord (ISO/IEC 14496-15, 5.3.3.1).
pub fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut c = vec![1u8];
    let profile = sps.get(1).copied().unwrap_or(66);
    c.push(profile);
    c.push(sps.get(2).copied().unwrap_or(0));
    c.push(sps.get(3).copied().unwrap_or(31));
    c.push(0xff); // 4-byte NAL lengths
    c.push(0xe1); // one SPS
    c.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    c.extend_from_slice(sps);
    c.push(1); // one PPS
    c.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    c.extend_from_slice(pps);
    if matches!(profile, 100 | 110 | 122 | 144) {
        // High profiles: chroma 4:2:0, 8 bit, no SPS extensions.
        c.extend_from_slice(&[0xfc | 1, 0xf8, 0xf8, 0]);
    }
    c
}

/// HEVCDecoderConfigurationRecord (ISO/IEC 14496-15, 8.3.3.1).
pub fn hvcc(vps: &[u8], sps: &[u8], pps: &[u8]) -> Vec<u8> {
    // SPS: 2-byte NAL header, 1 byte (vps id, max_sub_layers, nesting), then
    // profile_tier_level: 1 + 4 + 6 + 1 bytes.
    let r = rbsp(sps);
    let ptl: Vec<u8> = if r.len() >= 15 { r[3..15].to_vec() } else { vec![1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 90] };
    let nesting = r.get(2).map(|b| b & 1).unwrap_or(1);
    let sub_layers = r.get(2).map(|b| ((b >> 1) & 7) + 1).unwrap_or(1);
    let mut c = vec![1u8];
    c.extend_from_slice(&ptl);
    c.extend_from_slice(&[0xf0, 0x00]); // min_spatial_segmentation_idc
    c.push(0xfc); // parallelismType
    c.push(0xfc | 1); // chroma 4:2:0
    c.push(0xf8); // luma 8 bit
    c.push(0xf8); // chroma 8 bit
    c.extend_from_slice(&[0, 0]); // avgFrameRate
    c.push((sub_layers << 3) | (nesting << 2) | 3);
    c.push(3); // arrays: VPS, SPS, PPS
    for (t, nal) in [(32u8, vps), (33, sps), (34, pps)] {
        c.push(0x80 | t);
        c.extend_from_slice(&1u16.to_be_bytes());
        c.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        c.extend_from_slice(nal);
    }
    c
}

/// `avc1` / `hvc1` VisualSampleEntry box.
pub fn sample_entry(codec: VideoCodec, width: u32, height: u32, config: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0u8; 6]);
    b.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    b.extend_from_slice(&[0u8; 16]);
    b.extend_from_slice(&(width as u16).to_be_bytes());
    b.extend_from_slice(&(height as u16).to_be_bytes());
    b.extend_from_slice(&[0, 0x48, 0, 0, 0, 0x48, 0, 0]); // 72 dpi
    b.extend_from_slice(&[0u8; 4]);
    b.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    b.extend_from_slice(&[0u8; 32]); // compressorname
    b.extend_from_slice(&[0x00, 0x18, 0xff, 0xff]); // depth, pre_defined -1
    match codec {
        VideoCodec::H265 => {
            b.extend_from_slice(&bx(b"hvcC", config));
            bx(b"hvc1", &b)
        }
        _ => {
            b.extend_from_slice(&bx(b"avcC", config));
            bx(b"avc1", &b)
        }
    }
}

/// Sample entry from parameter sets (raw NAL units, no start codes).
pub fn sample_entry_from_params(codec: VideoCodec, width: u32, height: u32, nals: &[&[u8]]) -> Option<Vec<u8>> {
    match (codec, nals) {
        (VideoCodec::H264, [sps, pps]) => Some(sample_entry(codec, width, height, &avcc(sps, pps))),
        (VideoCodec::H265, [vps, sps, pps]) => Some(sample_entry(codec, width, height, &hvcc(vps, sps, pps))),
        _ => None,
    }
}

/// Recordings of earlier versions carry the parameter sets as Annex B in avcC/hvcC, which
/// players reject: rebuild a correct `stsd` box from them.
fn fix_stsd(stsd_box: &[u8], width: u32, height: u32) -> Vec<u8> {
    // stsd: 8 header + 4 version/flags + 4 entry_count, then the entry box.
    if stsd_box.len() < 16 + 8 + 78 + 8 {
        return stsd_box.to_vec();
    }
    let entry = &stsd_box[16..];
    let typ = &entry[4..8];
    let codec = match typ {
        b"avc1" | b"avc3" => VideoCodec::H264,
        b"hvc1" | b"hev1" => VideoCodec::H265,
        _ => return stsd_box.to_vec(),
    };
    let cfg_start = 8 + 78;
    let cfg_size = be32(entry, cfg_start) as usize;
    if cfg_start + cfg_size > entry.len() || cfg_size < 12 {
        return stsd_box.to_vec();
    }
    let payload = &entry[cfg_start + 8..cfg_start + cfg_size];
    let annexb = payload.starts_with(&[0, 0, 0, 1]) || payload.starts_with(&[0, 0, 1]);
    if !annexb {
        return stsd_box.to_vec();
    }
    let nals: Vec<&[u8]> = annexb_nals(payload).into_iter().filter(|n| !n.is_empty()).collect();
    let pick = |t: u8| -> Option<&[u8]> {
        nals.iter()
            .copied()
            .find(|n| if codec == VideoCodec::H264 { n[0] & 0x1f == t } else { (n[0] >> 1) & 0x3f == t })
    };
    let entry_new = match codec {
        VideoCodec::H264 => match (pick(7), pick(8)) {
            (Some(s), Some(p)) => sample_entry(codec, width, height, &avcc(s, p)),
            _ => return stsd_box.to_vec(),
        },
        _ => match (pick(32), pick(33), pick(34)) {
            (Some(v), Some(s), Some(p)) => sample_entry(codec, width, height, &hvcc(v, s, p)),
            _ => return stsd_box.to_vec(),
        },
    };
    let mut body = vec![0u8; 4];
    body.extend_from_slice(&1u32.to_be_bytes());
    body.extend_from_slice(&entry_new);
    bx(b"stsd", &body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_to_regular() {
        // Minimal avc1 sample entry (copied as-is into the result).
        let mut se = Vec::new();
        se.extend_from_slice(&[0u8; 6]);
        se.extend_from_slice(&1u16.to_be_bytes());
        se.extend_from_slice(&[0u8; 16]);
        se.extend_from_slice(&64u16.to_be_bytes());
        se.extend_from_slice(&48u16.to_be_bytes());
        se.extend_from_slice(&[0u8; 50]);
        let se = bx(b"avc1", &se);
        let dir = std::env::temp_dir().join("napcam-rec-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.mp4");
        let mut r = Mp4Recorder::create(&path, VideoCodec::H264, &se, 64, 48).unwrap();
        let key = [0u8, 0, 0, 1, 0x65, 1, 2, 3];
        let p = [0u8, 0, 0, 1, 0x41, 9, 9];
        for gop in 0..3 {
            for i in 0..5 {
                let ts = (gop * 5 + i) as i64 * 3600;
                if i == 0 {
                    r.push(&key, ts, true).unwrap()
                } else {
                    r.push(&p, ts, false).unwrap()
                }
            }
        }
        r.finish().unwrap();
        assert!(!part_path(&path).exists());
        let b = std::fs::read(&path).unwrap();
        let top = children(&b, 0, b.len());
        let names: Vec<_> = top.iter().map(|t| t.0).collect();
        assert_eq!(names, vec![*b"ftyp", *b"moov", *b"mdat"]);
        let mdat = find(&top, b"mdat").unwrap();
        // 3 key frames of 8 bytes (4+4) + 12 P frames of 7 bytes (4+3), length-prefixed NALs
        assert_eq!(mdat.2 - mdat.1, 3 * 8 + 12 * 7);
        assert_eq!(&b[mdat.1 + 4..mdat.1 + 8], &[0x65, 1, 2, 3]);
        // stco/co64 points at the first sample
        let co = b.windows(4).position(|w| w == b"co64").unwrap();
        let off = u64::from_be_bytes(b[co + 12..co + 20].try_into().unwrap()) as usize;
        assert_eq!(off, mdat.1);
        // empty recording: no file left
        let path2 = dir.join("leer.mp4");
        let r2 = Mp4Recorder::create(&path2, VideoCodec::H264, &se, 64, 48).unwrap();
        r2.finish().unwrap();
        assert!(!path2.exists() && !part_path(&path2).exists());
    }

    #[test]
    fn avc_config() {
        let sps = [0x67u8, 0x4d, 0x00, 0x1f, 0x96, 0x35];
        let pps = [0x68u8, 0xee, 0x31, 0xb2];
        let c = avcc(&sps, &pps);
        assert_eq!(&c[..6], &[1, 0x4d, 0x00, 0x1f, 0xff, 0xe1]);
        assert_eq!(&c[6..8], &[0, 6]);
        assert_eq!(c[14], 1);
        // A broken (Annex B) stsd from an older recording is rebuilt.
        let mut annexb = vec![0u8, 0, 0, 1];
        annexb.extend_from_slice(&sps);
        annexb.extend_from_slice(&[0, 0, 0, 1]);
        annexb.extend_from_slice(&pps);
        let broken = sample_entry(VideoCodec::H264, 1280, 720, &annexb);
        let mut body = vec![0u8; 4];
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&broken);
        let fixed = fix_stsd(&bx(b"stsd", &body), 1280, 720);
        let k = fixed.windows(4).position(|w| w == b"avcC").unwrap();
        assert_eq!(&fixed[k + 4..k + 10], &[1, 0x4d, 0x00, 0x1f, 0xff, 0xe1]);
        let h = hvcc(&[0x40, 1, 0x0c], &[0x42, 1, 1, 1, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 90, 0xa0], &[0x44, 1, 0xc0]);
        assert_eq!(h[0], 1);
        assert_eq!(h[1], 1); // general_profile_idc 1 (Main)
        assert_eq!(h[12], 90); // level
        assert_eq!(h[22], 3); // three arrays
    }

    #[test]
    fn split_nals() {
        let d = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        let n = annexb_nals(&d);
        assert_eq!(n, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]);
        let l = annexb_to_lengths(&d, VideoCodec::H264);
        assert_eq!(l, vec![0, 0, 0, 3, 0x65, 9, 9]);
    }
}
