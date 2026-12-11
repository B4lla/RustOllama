//! Ephemeral terminal screen for a trusted local renderer. No scrollback,
//! hyperlinks, clipboard, device responses, terminal queries or export.
//! Deliberately limited VT subset: unsupported sequences are discarded.
//! Unicode cells are conservative single-column approximations, not full
//! grapheme/width support; a complete native renderer remains separate.
use super::{View,ViewError};
const MAX_ROWS:usize=80;
const MAX_COLS:usize=240;
const MAX_PARAMS:usize=8;
#[derive(Clone,Copy,PartialEq,Eq)]
pub struct Cell{pub character:char,pub foreground:u8,pub background:u8,pub bold:bool}
impl Default for Cell{fn default()->Self{Self{character:' ',foreground:7,background:0,bold:false}}}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Parse{Text,Escape,Csi,String,StringEscape,EscapeTail}
pub struct Screen{
    rows:usize,cols:usize,cells:Vec<Cell>,row:usize,col:usize,
    style:Cell,parse:Parse,params:[u16;MAX_PARAMS],count:usize,invalid:bool,
    utf8:[u8;4],utf8_len:usize,utf8_need:usize,wrap:bool,
}
impl Screen{
    pub fn new(rows:usize,cols:usize)->Result<Self,ViewError>{
        if rows==0||rows>MAX_ROWS||cols==0||cols>MAX_COLS{return Err(ViewError::Failed);}
        Ok(Self{rows,cols,cells:vec![Cell::default();rows*cols],row:0,col:0,
            style:Cell::default(),parse:Parse::Text,params:[0;MAX_PARAMS],count:1,invalid:false,
            utf8:[0;4],utf8_len:0,utf8_need:0,wrap:false})
    }
    /// Only the currently visible cells, borrowed for synchronous painting
    /// inside the trusted local UI. No raw bytes or history.
    pub fn visible(&self)->(&[Cell],usize,usize){(&self.cells,self.rows,self.cols)}
    pub fn cursor(&self)->(usize,usize){(self.row,self.col)}
    fn newline(&mut self){
        self.wrap=false;
        if self.row+1<self.rows{self.row+=1;}else{
            self.cells.copy_within(self.cols..,0);
            let start=(self.rows-1)*self.cols;
            self.cells[start..].fill(Cell::default());
        }
    }
    fn put(&mut self,ch:char){
        if ch.is_control(){return;}
        if self.wrap{self.col=0;self.newline();}
        let mut cell=self.style;cell.character=ch;
        self.cells[self.row*self.cols+self.col]=cell;
        if self.col+1==self.cols{self.wrap=true;}else{self.col+=1;}
    }
    fn reset_utf8(&mut self){self.utf8.fill(0);self.utf8_len=0;self.utf8_need=0;}
    fn text_byte(&mut self,b:u8){
        if self.utf8_need!=0{
            if b&0xc0==0x80{
                self.utf8[self.utf8_len]=b;self.utf8_len+=1;
                if self.utf8_len==self.utf8_need{
                    let ch=std::str::from_utf8(&self.utf8[..self.utf8_len]).ok()
                        .and_then(|s|s.chars().next()).unwrap_or('\u{fffd}');
                    self.reset_utf8();self.put(ch);
                }
                return;
            }
            self.reset_utf8();self.put('\u{fffd}');
        }
        match b{
            0x1b=>self.parse=Parse::Escape,
            b'\r'=>{self.col=0;self.wrap=false;},
            b'\n'|0x0b|0x0c=>self.newline(),
            8=>{self.col=self.col.saturating_sub(1);self.wrap=false;},
            b'\t'=>{self.col=((self.col/8+1)*8).min(self.cols-1);self.wrap=false;},
            0x20..=0x7e=>self.put(char::from(b)),
            0xc2..=0xdf|0xe0..=0xef|0xf0..=0xf4=>{
                self.utf8[0]=b;self.utf8_len=1;self.utf8_need=if b<0xe0{2}else if b<0xf0{3}else{4};
            }
            // Ignore standalone C1 controls rather than expose actions.
            0x80..=0x9f=>{},
            0xa0..=0xff=>self.put('\u{fffd}'),
            _=>{},
        }
    }
    fn csi_start(&mut self){self.params.fill(0);self.count=1;self.invalid=false;self.parse=Parse::Csi;}
    fn csi(&mut self,b:u8){
        if b==0x1b{self.parse=Parse::Escape;return;}
        if matches!(b,0x18|0x1a){self.parse=Parse::Text;return;}
        match b{
            b'0'..=b'9'=>{
                let p=&mut self.params[self.count-1];
                match p.checked_mul(10).and_then(|v|v.checked_add(u16::from(b-b'0'))){
                    Some(v)=>*p=v,None=>self.invalid=true,
                }
            }
            b';'=>{if self.count==MAX_PARAMS{self.invalid=true;}else{self.count+=1;}}
            0x40..=0x7e=>{if !self.invalid{self.execute(b);}self.parse=Parse::Text;}
            _=>self.invalid=true,
        }
    }
    fn execute(&mut self,b:u8){
        let n=usize::from(self.params[0].max(1));
        match b{
            b'A'=>self.row=self.row.saturating_sub(n),
            b'B'=>self.row=self.row.saturating_add(n).min(self.rows-1),
            b'C'=>self.col=self.col.saturating_add(n).min(self.cols-1),
            b'D'=>self.col=self.col.saturating_sub(n),
            b'G'=>self.col=(n-1).min(self.cols-1),
            b'H'|b'f'=>{self.row=(n-1).min(self.rows-1);self.col=(usize::from(self.params[1].max(1))-1).min(self.cols-1);}
            b'J'=>{
                let at=self.row*self.cols+self.col;
                match self.params[0]{0=>self.cells[at..].fill(Cell::default()),1=>self.cells[..=at].fill(Cell::default()),
                    2|3=>self.cells.fill(Cell::default()),_=>{}}
            }
            b'K'=>{
                let start=self.row*self.cols;let at=start+self.col;let end=start+self.cols;
                match self.params[0]{0=>self.cells[at..end].fill(Cell::default()),1=>self.cells[start..=at].fill(Cell::default()),
                    2=>self.cells[start..end].fill(Cell::default()),_=>{}}
            }
            b'm'=>{self.sgr();return;}
            _=>return, // No device responses or alternate screen effects.
        }
        self.wrap=false;
    }
    fn sgr(&mut self){
        let mut i=0;
        while i<self.count{
            match self.params[i]{
                0=>self.style=Cell::default(),1=>self.style.bold=true,22=>self.style.bold=false,
                30..=37=>self.style.foreground=(self.params[i]-30) as u8,
                40..=47=>self.style.background=(self.params[i]-40) as u8,
                90..=97=>self.style.foreground=(self.params[i]-90+8) as u8,
                100..=107=>self.style.background=(self.params[i]-100+8) as u8,
                39=>self.style.foreground=7,49=>self.style.background=0,
                38|48=>{
                    // Skip extended colour operands as a group rather than
                    // interpreting an RGB component as another SGR command.
                    match self.params.get(i+1).filter(|_|i+1<self.count){
                        Some(5)=>i=i.saturating_add(2),
                        Some(2)=>i=i.saturating_add(4),
                        _=>break,
                    }
                }
                _=>{},
            }
            i+=1;
        }
    }
    fn byte(&mut self,b:u8){
        match self.parse{
            Parse::Text=>self.text_byte(b),
            Parse::Escape=>match b{
                b'['=>self.csi_start(),
                b']'|b'P'|b'X'|b'^'|b'_'=>self.parse=Parse::String,
                0x20..=0x2f=>self.parse=Parse::EscapeTail,
                0x1b=>{},
                _=>self.parse=Parse::Text,
            },
            Parse::EscapeTail=>{if b==0x1b{self.parse=Parse::Escape;}else if !(0x20..=0x2f).contains(&b){self.parse=Parse::Text;}},
            Parse::Csi=>self.csi(b),
            // OSC/DCS/APC/PM/SOS: discard through terminator, across chunks.
            Parse::String=>match b{7|0x9c|0x18|0x1a=>self.parse=Parse::Text,0x1b=>self.parse=Parse::StringEscape,_=>{}},
            Parse::StringEscape=>match b{b'\\'|7|0x9c|0x18|0x1a=>self.parse=Parse::Text,0x1b=>{},_=>self.parse=Parse::String},
        }
    }
    fn wipe(&mut self){
        self.cells.fill(Cell::default());self.row=0;self.col=0;self.wrap=false;
        self.style=Cell::default();self.parse=Parse::Text;self.params.fill(0);
        self.count=1;self.invalid=false;self.reset_utf8();
    }
}
impl View for Screen{
    fn render_live(&mut self,bytes:&[u8])->Result<(),ViewError>{
        if bytes.len()>super::MAX_CHUNK{return Err(ViewError::Failed);}
        for &b in bytes{self.byte(b);}
        Ok(())
    }
    fn clear(&mut self)->Result<(),ViewError>{self.wipe();Ok(())}
}
impl Drop for Screen{fn drop(&mut self){self.wipe();}}
