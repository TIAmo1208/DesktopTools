//! 主题字体仅交给 DirectWrite 的内存加载器；不安装系统字体、不落解包临时文件。
use windows::{core::{Error, Interface, Result}, Win32::{Foundation::E_INVALIDARG, Graphics::DirectWrite::*}};

pub(crate) const UI_FAMILIES: [&str; 4] = ["Microsoft YaHei UI", "Microsoft YaHei", "SimSun", "Segoe UI"];
pub(crate) const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;

/// 集合与实际族名同寿命；最后释放加载器登记，避免热切换时在共享工厂里积累字体。
pub(crate) struct PrivateFont {
    pub collection: IDWriteFontCollection,
    pub family: String,
    fallback: IDWriteFontFallback,
    file: IDWriteFontFile, // 已校验并解包的同一份字体，供原生编辑控件按需借用。
    _registration: Registration,
}
/// 仅在该编辑窗存活时保留进程私有 GDI 字体；不是系统安装，也不广播字体变更。
pub(crate) struct EditFontResource(windows::Win32::Foundation::HANDLE);
impl Drop for EditFontResource {
    fn drop(&mut self) { unsafe { let _ = windows::Win32::Graphics::Gdi::RemoveFontMemResourceEx(self.0); } }
}
struct Registration(IDWriteFactory5, IDWriteInMemoryFontFileLoader);
impl Drop for Registration {
    fn drop(&mut self) { unsafe { let _ = self.0.UnregisterFontFileLoader(&self.1); } }
}

/// 注册清单前让系统解析器确认字体确实可用；不发布到系统字体列表。
pub(crate) fn validate(bytes: &[u8]) -> Result<()> {
    let write = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED) }?;
    PrivateFont::load(&write, bytes).map(drop)
}

impl PrivateFont {
    /// 绘制与测量格式都使用同一逐字回退对象，未覆盖字符再交给系统默认回退。
    pub fn apply_fallback(&self, format: &IDWriteTextFormat) -> Result<()> {unsafe { format.cast::<IDWriteTextFormat1>()?.SetFontFallback(&self.fallback) }}

    /// GDI 不识别主题别名；使用 DWrite 映射出的 LOGFONT 和已经验证的原始 sfnt 流。
    pub fn edit_font(&self) -> Result<(EditFontResource, windows::Win32::Graphics::Gdi::LOGFONTW)> {
        use windows::Win32::Graphics::Gdi::*;
        unsafe {
            let face=self.collection.GetFontFamily(0)?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL,DWRITE_FONT_STRETCH_NORMAL,DWRITE_FONT_STYLE_NORMAL)?;
            let mut log=LOGFONTW::default(); let mut system=windows::core::BOOL(0);
            self._registration.0.GetGdiInterop()?.ConvertFontToLOGFONT(&face,&mut log,&mut system)?;
            let (mut key,mut key_len)=(std::ptr::null_mut(),0);
            self.file.GetReferenceKey(&mut key,&mut key_len)?;
            let stream=self.file.GetLoader()?.CreateStreamFromKey(key,key_len)?;
            let len=stream.GetFileSize()?;
            if len==0 || len>MAX_UNPACKED {return Err(Error::new(E_INVALIDARG,"编辑字体尺寸无效"));}
            let (mut data,mut context)=(std::ptr::null_mut(),std::ptr::null_mut());
            stream.ReadFileFragment(&mut data,0,len,&mut context)?;
            let mut count=0; let handle=AddFontMemResourceEx(data,len as u32,None,&raw mut count);
            stream.ReleaseFileFragment(context);
            if handle.is_invalid() {return Err(Error::new(E_INVALIDARG,"编辑控件无法载入主题字体"));}
            Ok((EditFontResource(handle),log))
        }
    }

    pub fn load(write: &IDWriteFactory, bytes: &[u8]) -> Result<Self> {
        let invalid = |msg| Error::new(E_INVALIDARG, msg);
        if bytes.is_empty() || bytes.len() as u64 > MAX_FILE { return Err(invalid("主题字体为空或超过 16 MiB")); }
        let factory: IDWriteFactory5 = write.cast()?;
        unsafe {
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let registration = Registration(factory.clone(),loader);
            let reference = |data, size| registration.1.CreateInMemoryFontFileReference(write,data,size,None);
            let kind = factory.AnalyzeContainerType(bytes.as_ptr().cast(),bytes.len() as u32);
            let file = if kind == DWRITE_CONTAINER_TYPE_UNKNOWN {
                reference(bytes.as_ptr().cast(),bytes.len() as u32)?
            } else {
                // WOFF/WOFF2 的 totalSfntSize 位于相同位置。先限声明，再限系统实际返回的大小。
                let header = bytes.get(16..20).ok_or_else(||invalid("字体容器头不完整"))?;
                let declared=u32::from_be_bytes(header.try_into().unwrap());
                if declared==0 || u64::from(declared)>MAX_UNPACKED {return Err(invalid("字体解包尺寸无效"));}
                let stream=factory.UnpackFontFile(kind,bytes.as_ptr().cast(),bytes.len() as u32)?;
                let len=stream.GetFileSize()?;
                if len==0 || len>MAX_UNPACKED {return Err(invalid("字体解包尺寸无效"));}
                let (mut data, mut context)=(std::ptr::null_mut(),std::ptr::null_mut());
                stream.ReadFileFragment(&mut data,0,len,&mut context)?;
                // owner=None 表示 DWrite 复制字节；无论建引用成功与否均释放流片段。
                let file=reference(data,len as u32);
                stream.ReleaseFileFragment(context);
                file?
            };
            let builder=factory.CreateFontSetBuilder()?;
            builder.AddFontFile(&file)?;
            let collection: IDWriteFontCollection=factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?.cast()?;
            if collection.GetFontFamilyCount()!=1 {return Err(invalid("单个主题字体文件必须能解析为一个字族"));}
            let names=collection.GetFontFamily(0)?.GetFamilyNames()?;
            let len=names.GetStringLength(0)? as usize;
            if len==0 || len>255 {return Err(invalid("字体内部族名长度无效"));}
            let mut buf=vec![0u16;len+1]; names.GetString(0,&mut buf)?;
            let family=String::from_utf16(&buf[..len]).map_err(|_|invalid("字体内部族名编码无效"))?;
            if !crate::contracts::settings::is_font_family_name(&family) {return Err(invalid("字体内部族名无效"));}
            let mapping=factory.CreateFontFallbackBuilder()?;
            let names=UI_FAMILIES.map(windows::core::HSTRING::from);
            let pointers=names.each_ref().map(|name|name.as_ptr());
            mapping.AddMapping(&[DWRITE_UNICODE_RANGE {first:0,last:0x10ffff}], &pointers, None, windows::core::PCWSTR::null(), &windows::core::HSTRING::from(family.as_str()),1.)?;
            mapping.AddMappings(&factory.GetSystemFontFallback()?)?;
            Ok(Self {collection,family,file,fallback:mapping.CreateFontFallback()?,_registration:registration})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// MapCharacters 消费真实 UTF-16 文本，不用系统已安装同名字族代替私有集合。
    #[windows::core::implement(IDWriteTextAnalysisSource)]
    struct SampleText(Vec<u16>);
    impl IDWriteTextAnalysisSource_Impl for SampleText_Impl {
        fn GetTextAtPosition(&self,p:u32,s:*mut *mut u16,n:*mut u32)->Result<()> {let rest=self.0.get(p as usize..).unwrap_or_default(); unsafe{*n=rest.len() as u32; *s=if rest.is_empty(){std::ptr::null_mut()}else{rest.as_ptr().cast_mut()};} Ok(())}
        fn GetTextBeforePosition(&self,p:u32,s:*mut *mut u16,n:*mut u32)->Result<()> {let first=self.0.get(..p as usize).unwrap_or_default();unsafe{*n=first.len() as u32;*s=if first.is_empty(){std::ptr::null_mut()}else{first.as_ptr().cast_mut()};} Ok(())}
        fn GetParagraphReadingDirection(&self)->DWRITE_READING_DIRECTION {DWRITE_READING_DIRECTION_LEFT_TO_RIGHT}
        fn GetLocaleName(&self,p:u32,n:*mut u32,s:*mut *mut u16)->Result<()> {unsafe{*n=(self.0.len() as u32).saturating_sub(p);*s=windows::core::w!("zh-CN").as_ptr().cast_mut();} Ok(())}
        fn GetNumberSubstitution(&self,p:u32,n:*mut u32,out:windows::core::OutRef<'_,IDWriteNumberSubstitution>)->Result<()> {unsafe{*n=(self.0.len() as u32).saturating_sub(p);}out.write(None)}
    }
    #[test]
    #[ignore = "需显式提供获准使用的本地 WOFF2 实物"]
    fn reads_real_woff2_without_installing_it() {
        let path=std::env::var_os("DESKTOP_TOOLS_FONT_FIXTURE").expect("需要 WOFF2 样本路径");
        let bytes=std::fs::read(path).unwrap(); assert!(bytes.starts_with(b"wOF2"));
        let write=unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED) }.unwrap();
        let font=PrivateFont::load(&write,&bytes).unwrap();
        assert!(!font.family.is_empty()); assert_eq!(unsafe {font.collection.GetFontFamilyCount()},1);
        unsafe {
            let base=font.collection.GetFontFamily(0).unwrap().GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL,DWRITE_FONT_STRETCH_NORMAL,DWRITE_FONT_STYLE_NORMAL).unwrap();
            let missing=['😀','א','Ж','한'].into_iter().find(|ch| !base.HasCharacter(*ch as u32).unwrap().as_bool()).expect("样本应缺至少一种系统支持的字形");
            let source:IDWriteTextAnalysisSource=SampleText(missing.to_string().encode_utf16().collect()).into();
            let (mut span,mut actual,mut scale)=(0,None,0.);
            font.fallback.MapCharacters(&source,0,missing.len_utf16() as u32,&font.collection,&windows::core::HSTRING::from(font.family.as_str()),DWRITE_FONT_WEIGHT_NORMAL,DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,&mut span,&mut actual,&mut scale).unwrap();
            let mapped=actual.expect("系统回退必须提供真实字族");
            assert_eq!(span,missing.len_utf16() as u32); assert!(mapped.HasCharacter(missing as u32).unwrap().as_bool());
            assert_ne!(mapped.GetFontFamily().unwrap().GetFontCollection().unwrap(),font.collection);
        }
        let mut oversized=bytes; oversized[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(PrivateFont::load(&write,&oversized).is_err());
    }
}
