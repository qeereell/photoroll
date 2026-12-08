use std::{
    fs::File,
    sync::{Arc, Mutex},
};
use windows::{
    core::{implement, Ref, HRESULT, PCWSTR},
    Win32::{
        Foundation::E_ABORT,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::Shell::*,
    },
};

use super::duplicates::Candidate;

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Default)]
struct Receipt {
    error: Option<String>,
    recycled: bool,
}

#[implement(IFileOperationProgressSink)]
struct RecycleSink {
    target: Candidate,
    keep: Candidate,
    source: File,
    survivor: File,
    receipt: Arc<Mutex<Receipt>>,
}

impl IFileOperationProgressSink_Impl for RecycleSink_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.receipt.lock().unwrap().error =
                Some("Windows не предложила перемещение в корзину.".into());
            return Err(E_ABORT.into());
        }
        let current = self
            .keep
            .recheck_path()
            .and_then(|_| self.keep.finish(&self.survivor))
            .and_then(|_| self.target.recheck_path())
            .and_then(|_| self.target.finish(&self.source));
        if let Err(error) = current {
            self.receipt.lock().unwrap().error = Some(format!(
                "Один из файлов изменился или недоступен. Запустите поиск ещё раз. {error}"
            ));
            return Err(E_ABORT.into());
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        item: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        let mut receipt = self.receipt.lock().unwrap();
        receipt.recycled = result.is_ok() && item.as_ref().is_some();
        if !receipt.recycled && receipt.error.is_none() {
            receipt.error = Some(format!(
                "Windows не подтвердила перемещение в корзину ({result:?})."
            ));
        }
        Ok(())
    }

    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Err(E_ABORT.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

pub(super) fn recycle(
    target: &Candidate,
    keep: &Candidate,
    source: File,
    survivor: File,
) -> Result<(), String> {
    let shell_error = |error| format!("Не удалось переместить файл в корзину Windows. {error}");
    let path = super::video_shell::shell_path(target.path());
    // Shell paths on remote shares do not support the regular Windows Recycle Bin.
    if path.starts_with(r"\\") {
        return Err("Для этого пути корзина Windows недоступна.".into());
    }
    let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(shell_error)?;
        let _apartment = Apartment;
        let item: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).map_err(shell_error)?;
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER).map_err(shell_error)?;
        // Explicit recycle mode. Abort on any error, with no error dialog that
        // could offer a permanent delete as a fallback.
        operation
            .SetOperationFlags(
                FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE | FOF_NOERRORUI | FOF_SILENT,
            )
            .map_err(shell_error)?;
        let receipt = Arc::new(Mutex::new(Receipt::default()));
        let sink: IFileOperationProgressSink = RecycleSink {
            target: target.clone(),
            keep: keep.clone(),
            source,
            survivor,
            receipt: receipt.clone(),
        }
        .into();
        operation.DeleteItem(&item, &sink).map_err(shell_error)?;
        let performed = operation.PerformOperations();
        let receipt = receipt.lock().unwrap();
        if let Some(error) = &receipt.error {
            return Err(error.clone());
        }
        performed.map_err(shell_error)?;
        if operation
            .GetAnyOperationsAborted()
            .map_err(shell_error)?
            .as_bool()
            || !receipt.recycled
        {
            return Err("Windows не подтвердила перемещение файла в корзину.".into());
        }
    }
    Ok(())
}
