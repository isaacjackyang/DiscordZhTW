use crate::language::Language;

// Workers return stable diagnostics. Resolve them only when displaying the
// status so a language change also updates errors from earlier requests.
const DIAGNOSTICS: &[[&str; 5]] = &[
    [
        "已取消翻譯",
        "翻訳をキャンセルしました",
        "Translation canceled",
        "Traducción cancelada",
        "번역이 취소되었습니다",
    ],
    [
        "無法連線至本機翻譯引擎",
        "ローカル翻訳エンジンに接続できません",
        "Cannot connect to the local translation engine",
        "No se pudo conectar al motor de traducción local",
        "로컬 번역 엔진에 연결할 수 없습니다",
    ],
    [
        "翻譯結果不完整",
        "翻訳結果が不完全です",
        "Incomplete translation",
        "Traducción incompleta",
        "번역 결과가 불완전합니다",
    ],
    [
        "無法啟動本機翻譯引擎",
        "ローカル翻訳エンジンを起動できません",
        "Cannot start the local translation engine",
        "No se pudo iniciar el motor de traducción local",
        "로컬 번역 엔진을 시작할 수 없습니다",
    ],
    [
        "無法建立本機驗證金鑰",
        "ローカル認証キーを作成できません",
        "Cannot create a local authentication key",
        "No se pudo crear la clave de autenticación local",
        "로컬 인증 키를 만들 수 없습니다",
    ],
    [
        "找不到本機資料夾",
        "ローカルフォルダーが見つかりません",
        "Local folder not found",
        "No se encontró la carpeta local",
        "로컬 폴더를 찾을 수 없습니다",
    ],
    [
        "找不到 llama-server，請檢查程式路徑",
        "llama-server が見つかりません。パスを確認してください",
        "llama-server not found. Check the program path",
        "No se encontró llama-server. Revisa la ruta del programa",
        "llama-server를 찾을 수 없습니다. 프로그램 경로를 확인하세요",
    ],
    [
        "模型檔缺失，請執行 Get-Model.ps1",
        "モデルがありません。Get-Model.ps1 を実行してください",
        "Model missing. Run Get-Model.ps1",
        "Falta el modelo. Ejecuta Get-Model.ps1",
        "모델 파일이 없습니다. Get-Model.ps1을 실행하세요",
    ],
    [
        "無法建立本機翻譯程序群組",
        "翻訳プロセスグループを作成できません",
        "Cannot create the translation process group",
        "No se pudo crear el grupo de procesos de traducción",
        "번역 프로세스 그룹을 만들 수 없습니다",
    ],
    [
        "找不到引擎資料夾",
        "エンジンのフォルダーが見つかりません",
        "Engine folder not found",
        "No se encontró la carpeta del motor",
        "엔진 폴더를 찾을 수 없습니다",
    ],
    [
        "無法開啟本機模型",
        "ローカルモデルを開けません",
        "Cannot open the local model",
        "No se pudo abrir el modelo local",
        "로컬 모델을 열 수 없습니다",
    ],
    [
        "無法管理本機翻譯程序",
        "ローカル翻訳プロセスを管理できません",
        "Cannot manage the local translation process",
        "No se pudo gestionar el proceso de traducción local",
        "로컬 번역 프로세스를 관리할 수 없습니다",
    ],
    [
        "本機模型回應逾時",
        "ローカルモデルの応答がタイムアウトしました",
        "Local model timed out",
        "El modelo local no respondió a tiempo",
        "로컬 모델 응답 시간이 초과되었습니다",
    ],
    [
        "本機模型回應格式錯誤",
        "ローカルモデルの応答形式が無効です",
        "Invalid local model response format",
        "Formato de respuesta del modelo local no válido",
        "로컬 모델 응답 형식이 올바르지 않습니다",
    ],
];

impl Language {
    pub fn error_text(self, error: &str) -> &str {
        for &[zh, ja, en, es, ko] in DIAGNOSTICS {
            if error == zh {
                return self.pick(zh, ja, en, es, ko);
            }
        }
        error
    }
}

#[test]
fn localized_diagnostics_keep_recovery_steps_and_unknown_details() {
    for lang in Language::ALL {
        for &[original, ..] in DIAGNOSTICS {
            let text = lang.error_text(original);
            assert!(!text.is_empty());
            assert_eq!(text == original, lang == Language::TraditionalChinese);
            for name in ["llama-server", "Get-Model.ps1"] {
                assert_eq!(text.contains(name), original.contains(name));
            }
        }
        assert_eq!(lang.error_text("OS error 5"), "OS error 5");
    }
}
