use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::path::Path;
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{Foundation::HWND, Security::WinTrust::*},
};

pub fn verify(path: &Path, publisher: &Path) -> Result<()> {
    ensure!(
        signer(publisher)? == signer(path)?,
        "更新程序与当前程序的签名证书不一致。"
    );
    Ok(())
}

fn signer(path: &Path) -> Result<[u8; 32]> {
    let name = HSTRING::from(path.as_os_str());
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // The trust provider owns the signer pointers until WTD_STATEACTION_CLOSE.
    unsafe {
        let code = WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut trust).cast());
        let result = (|| {
            ensure!(
                code == 0,
                "{} 未通过 Windows 签名验证 ({code:#x})。",
                path.display()
            );
            let data = WTHelperProvDataFromStateData(trust.hWVTStateData);
            ensure!(!data.is_null(), "没有签名信息。");
            let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0);
            ensure!(!signer.is_null(), "缺少签名人。");
            let cert = WTHelperGetProvCertFromChain(signer, 0)
                .as_ref()
                .context("未找到签名证书。")?;
            let ctx = cert.pCert.as_ref().context("证书不可用。")?;
            ensure!(
                !ctx.pbCertEncoded.is_null() && ctx.cbCertEncoded > 0,
                "证书内容为空。"
            );
            Ok(Sha256::digest(std::slice::from_raw_parts(
                ctx.pbCertEncoded,
                ctx.cbCertEncoded as usize,
            ))
            .into())
        })();
        trust.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND(-1isize as _), &mut action, (&raw mut trust).cast());
        result
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn unsigned_binary_is_not_a_trust_anchor() {
        assert!(super::signer(&std::env::current_exe().unwrap()).is_err());
    }
}
