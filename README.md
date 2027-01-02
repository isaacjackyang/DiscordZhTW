# Discord 繁中翻譯 2.7.0

Windows x64 的 Discord 桌面翻譯工具。原生 Rust 視窗會跟隨目前頻道和捲動位置，支援繁體中文、日文、英文、西班牙文和韓文。翻譯在本機執行，可使用純 CPU 或一至兩張 NVIDIA 顯卡。

## 下載與安裝

1. 下載 [DiscordZhTW-v2.7.0-windows-x64.exe](https://github.com/isaacjackyang/DiscordZhTW/releases/download/v2.7.0/DiscordZhTW-v2.7.0-windows-x64.exe)（約 5.02 MB）。可用 [SHA256SUMS.txt](https://github.com/isaacjackyang/DiscordZhTW/releases/download/v2.7.0/SHA256SUMS.txt) 核對下載檔。若正在升級，請先複製需要保留的草稿並關閉舊版翻譯窗。
2. 雙擊 EXE，程式會自動偵測顯示卡、核對現有檔案並補齊缺少的元件。進度窗顯示目前檔案、下載量、速度及預計剩餘時間。取消或連線中斷後，重新執行即可接續下載。
3. 安裝完成後會自動開啟翻譯窗。日後雙擊桌面「Discord 繁中翻譯」即可使用，無須解壓縮、操作 PowerShell、安裝 Rust 或另開翻譯服務。

全新安裝需要網路，請先閱讀 [模型授權及適用地區](https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF/blob/265b2e615a7dc9b06c435dc878829ad99a512ba2/License.txt)。程式從 Hugging Face 下載 [Tencent HY-MT1.5-1.8B Q6_K](https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF) 模型（約 1.47 GB），並從 GitHub 下載 [llama.cpp b13837](https://github.com/ggml-org/llama.cpp/releases/tag/b13837)。若偵測到支援 CUDA 13、運算能力至少 7.5 且顯存達 3,500 MiB 的 NVIDIA 顯卡，會選擇 CUDA 版（約 657 MB，含 CPU 支援）。其他情況使用 CPU 版（約 28 MB）。下載與解壓縮期間建議保留 3 GB 可用磁碟空間。

安裝位置為 `%LOCALAPPDATA%\DiscordZhTW`。更新沿用原本的偏好設定，先核對模型及引擎檔案的 SHA-256，僅下載需要補齊的套件。若 Windows 缺少引擎使用的 Visual C++ 執行庫，單檔發行版會在自己的 `Runtime` 目錄補上缺少的 DLL。程式會在 `Previous` 備份被替換的舊版 EXE。驗證通過後會在 `installation.json` 記錄版本、大小和修改時間，日常啟動無須重新讀取整份模型。安裝完成後可以離線翻譯。

### 進階選項

- `--cpu` 首次安裝只下載 CPU 引擎，本次執行使用 CPU。日後更換顯卡可用 `--repair` 重新偵測。
- `--repair` 重新核對 SHA-256，檔案完整就不重新下載。
- `--offline` 禁止安裝程式連網，缺少必要檔案時會提示失敗。
- `--install-only` 背景安裝，完成後直接退出。可加 `--no-shortcut` 略過建立桌面捷徑。

## 閱讀訊息與翻譯回覆

視窗上方有兩個獨立的語言選單，各自記住上次的選擇。兩者都支援繁體中文、日文、英文、西班牙文和韓文，會自動辨識來源語言。

- **我看（Read）** 決定收到的 Discord 訊息翻成哪種語言。首次使用預設繁體中文，升級會沿用原本的目標語言。
- **對方看（Reply）** 決定下方「手動翻譯」區的回覆語言，預設英文。切換後會重新翻譯輸入框裡的文字，保留上方的訊息和反白範圍。

例如將「我看」設成繁體中文、「對方看」設成日文，在下方輸入「我們明天一起玩吧。」。停止打字約 0.3 秒後會開始翻譯，譯文如「明日一緒に遊ぼう。」。

1. 在 **輸入** 欄打字或貼上文字，用 **Enter** 換行。即使關閉上方的自動翻譯或尚未開啟 Discord，也可以翻譯回覆。
2. 確認譯文後，按 **複製譯文**，或在輸入欄或譯文欄按 **Ctrl+Enter** 複製完整譯文。也可以在譯文欄反白部分文字再按 **Ctrl+C**。回到 Discord 按 **Ctrl+V** 貼上，確認後自行送出。
3. 修改輸入會立即清除舊譯文。若翻譯失敗，可按 **重試**。點 **手動翻譯** 可以收合或展開，**清空** 會移除草稿和譯文。草稿不寫入偏好設定或頻道快取，關閉翻譯窗後即清除。

## 選取與複製

1. 在第一則訊息裡按住滑鼠左鍵，拖曳到最後一則訊息的任意位置。往上或往下都能選取。拖出文字區上緣或下緣可自動捲動。
2. 按 **Ctrl+C** 或右鍵選 **複製**。只複製選中的原文與譯文，保留換行，略過作者、時間和操作文字。雙語模式會按畫面順序複製兩種文字。若只要一種，先切到「譯文」或「原文」。
3. 如需保留對話者，從作者名稱開始拖曳，再按右鍵選 **連同作者與時間複製**。也可以在想要的段落上按右鍵，選 **複製整段**。
4. **Ctrl+A** 全選翻譯窗的訊息。按 **Esc** 取消選取。反白採用 Windows 原生選取色。選取期間暫緩更新同一頻道的文字區，複製或取消選取後可繼續更新。切換頻道會清除先前的選取。

![以自製的中西雙語範例跨選三則訊息](preview.png)

## 語言與顯示

- 點第一排的地球圖示 **介面語言 ▾**，可切換 **繁體中文、日本語、English、Español、한국어**。窄視窗只顯示地球圖示和箭頭。切換後立即更新視窗標題、按鈕、選單和狀態，下次開啟會沿用設定。介面文字內建於程式，切換時不會重載翻譯模型、變更翻譯目標或重新翻譯訊息。

- 點視窗上方的運算裝置按鈕或任一張顯卡卡片，可切換自動模式、純 CPU、單 GPU 或雙 GPU。若同時使用兩種引擎，按鈕會顯示 **CPU+GPU**。
- **單 GPU** 子選單可指定一張顯卡。**雙 GPU** 子選單可直接選一組兩張不同的顯卡。「自動選卡」會清除該模式的指定卡，交由程式選擇。主選單的勾號表示目前設定的模式，子選單分別記住單卡及雙卡的選擇。
- 顯卡編號以 NVIDIA 回報的索引為準。程式以每張卡的 UUID 記住選擇，型號相同或下次開機編號改變都能分辨。選單的可用顯存為最近一次偵測值，切換前會先釋放原本的引擎，再重新確認可用顯存。
- 切換 **我看** 會取消原本的頻道翻譯，自動翻譯開啟時會重新翻譯目前可見的文字。目標為繁體中文時，簡體中文會使用 OpenCC 字典轉換。
- 同一則訊息混用多種語言時，程式會依標點、空格和語言特徵分段，同語言的相鄰句子盡量一起翻譯。已是繁中的獨立句子會保留原文。程式碼、網址及 Discord 提及會保留，原有換行也會保留。
- 目標為繁體中文時，常見的純漢字日文如「立入禁止」「準備完了」「本日20時配信開始」可直接翻譯。其他帶有日文特徵的片段會交給本機模型按日語翻譯。
- **自動翻譯** 預設開啟。關閉時取消待處理的頻道翻譯、釋放模型並顯示原文，仍可點選單則「翻譯」。手動輸入的回覆若還在翻譯，會重新啟動引擎繼續處理。若翻譯失敗，可點「重試」。
- **譯文、雙語、原文** 控制整個翻譯窗，與自動翻譯開關分開。點單則訊息的 **顯示原文** 或 **顯示譯文**，該則就會同時顯示譯文和原文。按 **收起原文** 或 **收起譯文** 可回到剛才的單語顯示。其他訊息和上方的顯示模式都不會改變。相同文字只列一次。
- **最新** 移至底部，**置頂** 將翻譯窗固定在其他視窗上方，**A−、A+** 可調整字級。關閉翻譯窗會結束私人翻譯服務。

## 切換頻道與效能

- 每張使用中的顯卡各有一張單行卡片，顯示編號、型號、**GPU 使用率** 和 **VRAM 已用量／總容量**（GiB）。數字包含遊戲及其他程式使用的資源。空間足夠時，數值旁會顯示進度條。雙卡在寬視窗並排，在窄視窗上下排列。純 CPU 模式隱藏所有顯卡卡片。
- 程式透過 NVIDIA 驅動程式的 NVML 約每秒更新一次。若無法使用 NVML，會改由背景的 `nvidia-smi` 降低頻率查詢。無法取得的數值顯示「—」。使用純 CPU 或最小化翻譯窗時暫停監測。
- 每隔約 40 毫秒檢查 Discord 視窗標題是否變動。換頻道時會提前讀取可見訊息，取消舊頻道工作，並行翻譯新畫面。若 Discord 尚未更新標題或兩個頻道標題相同，則由定期掃描偵測切換。
- 同頻道的相同內容只需翻譯一次。最近的譯文最多暫存在記憶體 5 分鐘、共 192 則。切回頻道時，只有頻道與原文都相符的訊息會沿用譯文。變更目標語言、關閉自動翻譯、最小化或關閉 Discord、讀取失敗及結束程式都會清除快取。
- **自動模式** 依可用顯存及負載選擇裝置。兩張 NVIDIA 顯卡各有至少 5,500 MiB 可用顯存且使用率低於 40% 時，可同時使用兩張卡，合計最多並行處理 16 則訊息。
- **純 CPU** 只使用處理器。**單 GPU** 和 **雙 GPU** 分別使用一張或兩張可用顯存達 3,500 MiB 的 NVIDIA 顯卡。若指定卡未連接、顯存不足或無法載入，會改用其餘指定卡或 CPU，不會擅自使用其他顯卡。可用資源恢復後，再選一次原本的顯卡或組合即可重試。
- 切換裝置會重新載入引擎，保留現有譯文、雙語顯示和選取範圍，並接續處理尚未完成的訊息。關閉自動翻譯時仍可切換裝置，手動翻譯時才啟動引擎。下次開啟會沿用上次在選單勾選的模式。
- 若只想這次用 CPU，可關閉翻譯窗後在 PowerShell 執行下列指令。`--cpu` 或環境變數 `DISCORD_ZHTW_MAX_GPUS`（`0` 為純 CPU、`1` 為單 GPU）只在啟動時覆蓋設定，仍可在選單切換。

```powershell
& "$env:LOCALAPPDATA\DiscordZhTW\App\DiscordZhTW.exe" --cpu
```

## 本機執行與限制

主程式以 Rust 編寫，採用 Win32、Windows RichEdit 與 UI Automation，不需要 .NET、瀏覽器或 Discord 改版框架。會讀取桌面版 Discord 當前可見的文字訊息。Discord 最小化時暫停讀取。程式不讀取權杖、不代為傳送訊息，也不修改 Discord 安裝檔。

執行時請保留安裝目錄的 `App`、`Runtime` 及 `Models` 三個資料夾。主程式會自動啟動及關閉 llama.cpp。五種語言共用一個模型，不需要另開伺服器、安裝 Ollama 或設定 API 金鑰。OpenCC 字典已編入 Rust 主程式。

- 模型推論沿用本機的 [llama.cpp](https://github.com/ggml-org/llama.cpp) 原生執行檔及 [Tencent HY-MT1.5-1.8B GGUF](https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF) Q6_K 模型。引擎只監聽 `127.0.0.1` 的動態連接埠，每次啟動使用不同金鑰。優先選擇有足夠顯示記憶體的 NVIDIA 顯卡，否則嘗試 CPU。模型授權見 `Models\License.txt`，[OpenCC](https://github.com/BYVoid/OpenCC) 字典授權見 `App\OpenCC`。
- 翻譯窗不將對話寫入檔案。手動複製的文字交由 Windows 剪貼簿管理。使用者偏好設定保存在 `%LOCALAPPDATA%\DiscordZhTW\preferences.json`。
- 範圍限可見訊息正文，不含圖片、語音、附件、引用預覽及隱藏的暴雷內容。「明日」「大丈夫」等中日共用短詞單獨出現時，翻成繁中會保留原文。缺少分隔的混語、專有名詞與語境不明的純漢字仍可能誤判。無障礙介面若未提供格式，部分空白、分行、程式碼和提及可能改變。若 Discord 更新後無法讀到訊息，可檢查 `src\reader.rs`。

## 從原始碼建置與測試

需要 Windows x64、Rust MSVC 工具鏈、Visual Studio C++ 建置工具及 Windows SDK。在含有 `Cargo.toml` 的專案目錄執行 `cargo build --locked --release`，預設產物為 `target\release\DiscordZhTW.exe`。這個檔案已內建安裝流程、OpenCC 字典和授權聲明，可以單獨分發。舊版安裝腳本不參與單檔版的安裝。

製作包含翻譯引擎所需 Visual C++ 執行庫的版本時，請先將環境變數 `DISCORD_ZHTW_VC_REDIST` 設為 Visual Studio Redist 裡的 x64 `Microsoft.VC*.CRT` 目錄絕對路徑，並確認可分發這些元件。不設定時仍可建置，目標電腦須已有引擎所需的 Visual C++ x64 執行庫。更新 Rust 依賴時請同步更新 `THIRD-PARTY-NOTICES.txt`。更換 llama.cpp 版本時需一併更新封存檔大小、SHA-256 與 `src/setup` 中的逐檔驗證清單。

```powershell
cargo test --locked --release
cargo test --locked --release --bin DiscordZhTW installed_languages -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW installed_discord -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW channel_burst -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW rapid_channel_changes -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW switch_devices_live -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW select_physical_gpus -- --ignored --nocapture
cargo test --locked --release --bin DiscordZhTW installed_draft_languages -- --ignored --nocapture
```

第一項使用合成訊息驗證跨則拖曳與複製，不覆蓋使用者的剪貼簿。第二項用已安裝的模型測試五種目標語言。第三項需開啟有文字訊息的 Discord 聊天室，測試只輸出處理數量。第四項模擬初次載入、切換至三個新頻道及切回先前的頻道，每批 12 則不同的測試訊息，計時不含 Discord 載入、讀取及視窗繪製。第五項檢查翻譯進行中連續換頻道，最後一批 24 則是否全部完成。第六項依序切換四種裝置模式，檢查翻譯結果和既有內容。

第七項需要兩張可用顯卡，驗證指定各張顯卡、雙卡組合和缺卡回退時的實際翻譯與裝置名稱。第八項在關閉頻道自動翻譯時，用本機模型驗證五種回覆語言、換行和提及。

如需移除，關閉翻譯窗，移除桌面捷徑及 `%LOCALAPPDATA%\DiscordZhTW` 資料夾即可。該目錄也包含上一版的備份。程式沒有設定開機自動啟動或安裝常駐 Windows 服務。
