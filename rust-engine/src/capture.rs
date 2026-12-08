//! Opt-in bounded raw RX capture and offline replay to mono PCM16 WAV.
use std::io::{self,Read,Write,Seek,SeekFrom};
use crate::protocol::{Parser,Framing,Event};
pub const MAX_CAPTURE:u64=16*1024*1024;
pub struct Capture<W> { writer:W, written:u64, limit:u64 }
impl<W:Write> Capture<W> {
    pub fn new(writer:W,limit:u64)->Self { Self{writer,written:0,limit:limit.min(MAX_CAPTURE)} }
    pub fn append(&mut self,data:&[u8])->io::Result<()> {
        let n=data.len().min(self.limit.saturating_sub(self.written) as usize);
        self.writer.write_all(&data[..n])?;
        self.written+=n as u64; Ok(())
    }
    pub fn len(&self)->u64 { self.written }
    pub fn is_empty(&self)->bool { self.written==0 }
    pub fn into_inner(self)->W { self.writer }
}
#[derive(Default,Debug,PartialEq,Eq)]
pub struct Stats { pub raw_bytes:u64,pub audio_samples:u64,pub cat_replies:u64,pub malformed:u64 }
pub fn replay(mut input:impl Read,mut output:impl Write+Seek,rate:u32,framing:Framing)->io::Result<Stats> {
    if !(7000..=9000).contains(&rate) { return Err(io::Error::new(io::ErrorKind::InvalidInput,"invalid RX rate")); }
    output.write_all(&[0u8;44])?;
    let mut stats=Stats::default();
    let mut parser=Parser::new(framing);
    let mut buf=[0;512];
    loop {
        let n=input.read(&mut buf)?;
        if n==0 { break; }
        stats.raw_bytes+=n as u64;
        if stats.raw_bytes>MAX_CAPTURE { return Err(io::Error::new(io::ErrorKind::InvalidData,"capture exceeds 16 MiB")); }
        for e in parser.feed(&buf[..n],false) {
            match e {
                Event::Audio(bytes)=>{
                    stats.audio_samples+=bytes.len() as u64;
                    let pcm:Vec<u8>=bytes.iter().flat_map(|&x| ((i16::from(x)-128)*256).to_le_bytes()).collect();
                    output.write_all(&pcm)?;
                },
                Event::Cat(_)=>stats.cat_replies+=1,
                Event::Malformed=>stats.malformed+=1,
            }
        }
    }
    let data=(stats.audio_samples*2) as u32;
    let mut header=Vec::with_capacity(44);
    header.extend(b"RIFF"); header.extend((36+data).to_le_bytes()); header.extend(b"WAVEfmt ");
    header.extend(16u32.to_le_bytes());header.extend(1u16.to_le_bytes());header.extend(1u16.to_le_bytes());
    header.extend(rate.to_le_bytes());header.extend((rate*2).to_le_bytes());header.extend(2u16.to_le_bytes());header.extend(16u16.to_le_bytes());
    header.extend(b"data");header.extend(data.to_le_bytes());
    output.seek(SeekFrom::Start(0))?;output.write_all(&header)?;output.flush()?;
    Ok(stats)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn bounded_capture() {
        let mut c=Capture::new(Vec::new(),3);
        c.append(b"ab").unwrap();c.append(b"cdef").unwrap();c.append(b"z").unwrap();
        assert_eq!(c.len(),3); assert_eq!(c.into_inner(),b"abc");
    }
    #[test] fn wav_preserves_samples_not_cat() {
        let raw=b"US\x00\x80\xff;FA00007038600;US\x81;";
        let mut wav=std::io::Cursor::new(Vec::new());
        let stats=replay(raw.as_slice(),&mut wav,7825,Framing::Strict).unwrap();
        assert_eq!(stats.audio_samples,4);assert_eq!(stats.cat_replies,1);
        let bytes=wav.into_inner();
        assert_eq!(&bytes[..4],b"RIFF");assert_eq!(&bytes[24..28],&7825u32.to_le_bytes());
        assert_eq!(&bytes[40..44],&8u32.to_le_bytes());
        assert_eq!(&bytes[44..],&[0,128,0,0,0,127,0,1]);
    }
}
