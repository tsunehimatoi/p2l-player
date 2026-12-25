//! Multi-language catalog (zh_CN, en, ja, ko) aligned with PSD2Live's main editor,
//! with automatic OS locale detection and zero external dependencies.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    ZhCn,
    En,
    Ja,
    Ko,
}

impl Language {
    pub const ALL: [Language; 4] = [Language::ZhCn, Language::En, Language::Ja, Language::Ko];

    pub fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::En => "English",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
        }
    }

    pub fn from_locale_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            Self::ZhCn
        } else if lower.starts_with("ja") {
            Self::Ja
        } else if lower.starts_with("ko") {
            Self::Ko
        } else {
            Self::En
        }
    }

    /// Detects the user's preferred UI language from the OS locale (Windows `GetUserDefaultLocaleName`,
    /// Unix/macOS `LC_ALL`/`LC_MESSAGES`/`LANG`).
    pub fn detect_system() -> Self {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Globalization::GetUserDefaultLocaleName;
            let mut buf = [0u16; 85];
            let len = unsafe { GetUserDefaultLocaleName(&mut buf) };
            if len > 1 {
                let tag = String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]);
                return Self::from_locale_tag(&tag);
            }
        }

        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key) {
                if !val.is_empty() && !val.eq_ignore_ascii_case("c") && !val.eq_ignore_ascii_case("posix") {
                    return Self::from_locale_tag(&val);
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                for line in text.lines() {
                    let trimmed = line.trim().trim_matches(|c| c == '"' || c == ',' || c == '(' || c == ')');
                    if !trimmed.is_empty() {
                        return Self::from_locale_tag(trimmed);
                    }
                }
            }
        }

        Self::En
    }
}

/// All localized UI strings for one language.
pub struct Strings {
    pub app_title: &'static str,
    pub open_tip: &'static str,
    pub open_model: &'static str,
    pub open_dialog_title: &'static str,
    pub browse_folder_tip: &'static str,
    pub browse_folder: &'static str,
    pub browse_folder_dialog_title: &'static str,
    pub toggle_grid_tip: &'static str,
    pub grid_search_hint: &'static str,
    pub grid_scanning: &'static str,
    pub grid_models_unit: &'static str,
    pub grid_empty_dir: &'static str,
    pub grid_click_open_tip: &'static str,
    pub grid_tile_loading: &'static str,
    pub grid_tile_failed: &'static str,
    pub grid_choose_folder: &'static str,
    pub grid_back_single: &'static str,
    pub grid_cols_unit: &'static str,
    pub grid_cols_tip: &'static str,
    pub grid_filter: &'static str,
    pub grid_filter_format: &'static str,
    pub grid_filter_folder: &'static str,
    pub grid_filter_all_folders: &'static str,
    pub grid_filter_status: &'static str,
    pub grid_status_all: &'static str,
    pub grid_status_loaded: &'static str,
    pub grid_status_failed: &'static str,
    pub grid_filter_reset: &'static str,
    pub grid_search_syntax_hint: &'static str,
    pub grid_sort_name: &'static str,
    pub grid_sort_path: &'static str,
    pub grid_sort_kind: &'static str,
    pub grid_sort_modified: &'static str,
    pub grid_sort_size: &'static str,
    pub grid_sort_asc_tip: &'static str,
    pub grid_sort_desc_tip: &'static str,
    pub open_cubism_dialog_title: &'static str,
    pub drop_hint: &'static str,
    pub loading_prefix: &'static str,
    pub load_failed_prefix: &'static str,

    pub bg_dark: &'static str,
    pub bg_light: &'static str,
    pub bg_checker: &'static str,
    pub bg_clear: &'static str,
    pub bg_menu_header: &'static str,
    pub bg_tip: &'static str,

    pub fit_tip: &'static str,
    pub topmost_tip: &'static str,
    pub panel_tip: &'static str,
    pub close: &'static str,
    pub clear_search_tip: &'static str,

    pub play_pause_tip: &'static str,
    pub none: &'static str,
    pub stop_rest_pose: &'static str,
    pub speed_tip: &'static str,
    pub loop_tag: &'static str,

    pub tab_params: &'static str,
    pub tab_motion: &'static str,
    pub tab_options: &'static str,

    pub no_model: &'static str,
    pub search_params: &'static str,
    pub reset_all_tip: &'static str,
    pub double_click_reset_tip: &'static str,
    pub right_click_key_tip: &'static str,
    pub release_override: &'static str,
    pub group_default: &'static str,

    pub expressions: &'static str,
    pub default_expr: &'static str,
    pub motion_clips: &'static str,
    pub no_clips: &'static str,

    pub section_simulation: &'static str,
    pub physics: &'static str,
    pub auto_blink: &'static str,
    pub breathing: &'static str,
    pub cursor_gaze: &'static str,
    pub advanced_sim: &'static str,
    pub opacity: &'static str,

    pub section_appearance: &'static str,
    pub theme_label: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub language_label: &'static str,
    pub show_fps_opt: &'static str,

    pub section_window: &'static str,
    pub transparent_window_opt: &'static str,
    pub topmost_opt: &'static str,
    pub drag_hint_transparent: &'static str,

    pub section_runtime: &'static str,
    pub cubism_ready_prefix: &'static str,
    pub cubism_not_configured: &'static str,
    pub cubism_optional_hint: &'static str,
    pub locate_cubism: &'static str,
    pub cubism_loaded_suffix: &'static str,

    pub section_shortcuts: &'static str,
    pub sc_open: &'static str,
    pub sc_browse_folder: &'static str,
    pub sc_toggle_grid: &'static str,
    pub sc_fps: &'static str,
    pub sc_play: &'static str,
    pub sc_panel: &'static str,
    pub sc_transparent: &'static str,
    pub sc_topmost: &'static str,
    pub sc_reset: &'static str,
    pub sc_esc: &'static str,
}

pub fn tr(lang: Language) -> &'static Strings {
    match lang {
        Language::ZhCn => &ZH_CN,
        Language::En => &EN,
        Language::Ja => &JA,
        Language::Ko => &KO,
    }
}

const ZH_CN: Strings = Strings {
    app_title: "p2l-player",
    open_tip: "打开模型文件 (O)",
    open_model: "打开模型...",
    open_dialog_title: "打开 Live2D / p2lrt 模型",
    browse_folder_tip: "批量递归浏览目录 (B)",
    browse_folder: "批量浏览目录...",
    browse_folder_dialog_title: "选择要递归扫描的模型目录",
    toggle_grid_tip: "切换平铺网格 / 单模型视图 (G)",
    grid_search_hint: "筛选模型名称或目录...",
    grid_scanning: "正在扫描",
    grid_models_unit: "个模型",
    grid_empty_dir: "该目录下未找到支持的模型（.p2lrt / .model3.json / .moc3）",
    grid_click_open_tip: "点击打开单模型预览",
    grid_tile_loading: "加载中...",
    grid_tile_failed: "加载失败",
    grid_choose_folder: "换目录",
    grid_back_single: "单模型",
    grid_cols_unit: "列",
    grid_cols_tip: "每行列数（4–20，或 Ctrl+滚轮调整）",
    grid_filter: "筛选",
    grid_filter_format: "模型格式",
    grid_filter_folder: "子目录",
    grid_filter_all_folders: "全部目录",
    grid_filter_status: "加载状态",
    grid_status_all: "全部",
    grid_status_loaded: "已加载",
    grid_status_failed: "失败",
    grid_filter_reset: "重置筛选",
    grid_search_syntax_hint: "提示：空格分隔多词(与)，-词 排除",
    grid_sort_name: "名称",
    grid_sort_path: "目录",
    grid_sort_kind: "格式",
    grid_sort_modified: "时间",
    grid_sort_size: "大小",
    grid_sort_asc_tip: "当前升序（点击切换降序）",
    grid_sort_desc_tip: "当前降序（点击切换升序）",
    open_cubism_dialog_title: "选择 Live2DCubismCore 动态库",
    drop_hint: "拖入 .p2lrt、.model3.json、.moc3 或 .zip 模型文件",
    loading_prefix: "正在加载",
    load_failed_prefix: "加载失败",

    bg_dark: "深色",
    bg_light: "浅色",
    bg_checker: "棋盘格",
    bg_clear: "透明桌面",
    bg_menu_header: "画布背景",
    bg_tip: "画布背景",

    fit_tip: "重置视图 (R)",
    topmost_tip: "窗口置顶 (T)",
    panel_tip: "展开/收起参数与动画检查器 (Tab)",
    close: "收起",
    clear_search_tip: "清空筛选",

    play_pause_tip: "播放 / 暂停动画 (Space)",
    none: "无",
    stop_rest_pose: "停止 / 默认姿态",
    speed_tip: "切换播放倍速",
    loop_tag: "循环",

    tab_params: "参数",
    tab_motion: "动画",
    tab_options: "选项",

    no_model: "尚未加载模型。",
    search_params: "筛选参数...",
    reset_all_tip: "全部参数重置并交还动画",
    double_click_reset_tip: "双击重置并交还动画",
    right_click_key_tip: "右键吸附关键点",
    release_override: "重置并交还动画",
    group_default: "分组",

    expressions: "表情",
    default_expr: "默认",
    motion_clips: "动画片段",
    no_clips: "当前模型没有内置动画片段。",

    section_simulation: "预览与模拟",
    physics: "物理模拟",
    auto_blink: "自动眨眼",
    breathing: "呼吸",
    cursor_gaze: "视线跟随",
    advanced_sim: "高级蒙皮 / 布料模拟",
    opacity: "不透明度",

    section_appearance: "界面外观",
    theme_label: "主题",
    theme_dark: "深色",
    theme_light: "浅色",
    language_label: "语言",
    show_fps_opt: "显示 FPS (F)",

    section_window: "窗口与透明桌面",
    transparent_window_opt: "透明桌面模式 (D)",
    topmost_opt: "窗口置顶 (T)",
    drag_hint_transparent: "透明模式下：左键拖动窗口，右键/中键平移模型，滚轮缩放",

    section_runtime: "运行时",
    cubism_ready_prefix: "Cubism Core",
    cubism_not_configured: "Cubism Core：未配置（纯 .p2lrt 可直接使用）",
    cubism_optional_hint: "纯 .p2lrt 就绪 · Cubism Core 可选",
    locate_cubism: "指定 Cubism Core...",
    cubism_loaded_suffix: "已加载",

    section_shortcuts: "快捷键",
    sc_open: "打开模型",
    sc_browse_folder: "批量浏览目录",
    sc_toggle_grid: "切换平铺网格",
    sc_fps: "显示 / 隐藏 FPS",
    sc_play: "播放 / 暂停",
    sc_panel: "展开 / 收起面板",
    sc_transparent: "透明桌面模式",
    sc_topmost: "窗口置顶",
    sc_reset: "重置视角",
    sc_esc: "退出透明 / 收起面板",
};

const EN: Strings = Strings {
    app_title: "p2l-player",
    open_tip: "Open model file (O)",
    open_model: "Open Model...",
    open_dialog_title: "Open Live2D / p2lrt Model",
    browse_folder_tip: "Recursive batch browse folder (B)",
    browse_folder: "Browse Folder...",
    browse_folder_dialog_title: "Select Folder to Scan Models Recursively",
    toggle_grid_tip: "Toggle tiled grid / single view (G)",
    grid_search_hint: "Filter models by name or path...",
    grid_scanning: "Scanning",
    grid_models_unit: "models",
    grid_empty_dir: "No supported models found in this folder (.p2lrt / .model3.json / .moc3)",
    grid_click_open_tip: "Click to open in single model view",
    grid_tile_loading: "Loading...",
    grid_tile_failed: "Failed",
    grid_choose_folder: "Folder",
    grid_back_single: "Single",
    grid_cols_unit: "cols",
    grid_cols_tip: "Grid columns (4–20, or Ctrl+Wheel)",
    grid_filter: "Filter",
    grid_filter_format: "Format",
    grid_filter_folder: "Subfolder",
    grid_filter_all_folders: "All folders",
    grid_filter_status: "Load Status",
    grid_status_all: "All",
    grid_status_loaded: "Loaded",
    grid_status_failed: "Failed",
    grid_filter_reset: "Reset Filters",
    grid_search_syntax_hint: "Tip: spaces = AND, -term = exclude",
    grid_sort_name: "Name",
    grid_sort_path: "Folder",
    grid_sort_kind: "Format",
    grid_sort_modified: "Modified",
    grid_sort_size: "Size",
    grid_sort_asc_tip: "Ascending (click for descending)",
    grid_sort_desc_tip: "Descending (click for ascending)",
    open_cubism_dialog_title: "Locate Live2DCubismCore Library",
    drop_hint: "Drop a .p2lrt, .model3.json, .moc3, or .zip model here",
    loading_prefix: "Loading",
    load_failed_prefix: "Failed to load",

    bg_dark: "Dark",
    bg_light: "Light",
    bg_checker: "Grid",
    bg_clear: "Transparent",
    bg_menu_header: "Canvas Background",
    bg_tip: "Canvas background",

    fit_tip: "Reset view (R)",
    topmost_tip: "Always on top (T)",
    panel_tip: "Toggle parameter & motion panel (Tab)",
    close: "Close",
    clear_search_tip: "Clear filter",

    play_pause_tip: "Play / Pause motion (Space)",
    none: "None",
    stop_rest_pose: "Stop / Rest Pose",
    speed_tip: "Cycle playback speed",
    loop_tag: "loop",

    tab_params: "Params",
    tab_motion: "Motion",
    tab_options: "Options",

    no_model: "No model loaded.",
    search_params: "Filter parameters...",
    reset_all_tip: "Reset all parameters & release overrides",
    double_click_reset_tip: "Double-click to reset & release override",
    right_click_key_tip: "Right-click to snap key point",
    release_override: "Reset / Follow Animation",
    group_default: "Group",

    expressions: "Expressions",
    default_expr: "Default",
    motion_clips: "Motion Clips",
    no_clips: "This model has no embedded motion clips.",

    section_simulation: "Simulation",
    physics: "Physics",
    auto_blink: "Auto Blink",
    breathing: "Breathing",
    cursor_gaze: "Cursor Gaze",
    advanced_sim: "Advanced Skin / Cloth Sim",
    opacity: "Opacity",

    section_appearance: "Appearance",
    theme_label: "Theme",
    theme_dark: "Dark",
    theme_light: "Light",
    language_label: "Language",
    show_fps_opt: "Show FPS (F)",

    section_window: "Window & Transparent Desktop",
    transparent_window_opt: "Transparent Desktop (D)",
    topmost_opt: "Always on Top (T)",
    drag_hint_transparent: "In transparent mode: Left-drag moves window, Right/Middle-drag pans model, Wheel zooms",

    section_runtime: "Runtime",
    cubism_ready_prefix: "Cubism Core",
    cubism_not_configured: "Cubism Core: not configured (pure .p2lrt ready)",
    cubism_optional_hint: "Pure .p2lrt ready · Cubism Core optional",
    locate_cubism: "Locate Cubism Core...",
    cubism_loaded_suffix: "loaded",

    section_shortcuts: "Shortcuts",
    sc_open: "Open model",
    sc_browse_folder: "Batch browse folder",
    sc_toggle_grid: "Toggle tiled grid",
    sc_fps: "Show / Hide FPS",
    sc_play: "Play / Pause",
    sc_panel: "Toggle panel",
    sc_transparent: "Transparent desktop",
    sc_topmost: "Always on top",
    sc_reset: "Reset view",
    sc_esc: "Exit transparent / close panel",
};

const JA: Strings = Strings {
    app_title: "p2l-player",
    open_tip: "モデルを開く (O)",
    open_model: "モデルを開く...",
    open_dialog_title: "Live2D / p2lrt モデルを開く",
    browse_folder_tip: "フォルダを再帰的に一覧表示 (B)",
    browse_folder: "フォルダ一覧...",
    browse_folder_dialog_title: "モデルを検索するフォルダを選択",
    toggle_grid_tip: "グリッド / 単体表示を切替 (G)",
    grid_search_hint: "モデル名やパスで検索...",
    grid_scanning: "スキャン中",
    grid_models_unit: "件",
    grid_empty_dir: "対応モデルが見つかりませんでした（.p2lrt / .model3.json / .moc3）",
    grid_click_open_tip: "クリックして単体プレビューを開く",
    grid_tile_loading: "読込中...",
    grid_tile_failed: "読込失敗",
    grid_choose_folder: "フォルダ",
    grid_back_single: "単体表示",
    grid_cols_unit: "列",
    grid_cols_tip: "列数（4–20、または Ctrl+ホイール）",
    grid_filter: "絞込",
    grid_filter_format: "形式",
    grid_filter_folder: "サブフォルダ",
    grid_filter_all_folders: "すべて",
    grid_filter_status: "読込状態",
    grid_status_all: "すべて",
    grid_status_loaded: "読込済",
    grid_status_failed: "失敗",
    grid_filter_reset: "フィルタをリセット",
    grid_search_syntax_hint: "ヒント：スペース=AND、-語=除外",
    grid_sort_name: "名前",
    grid_sort_path: "フォルダ",
    grid_sort_kind: "形式",
    grid_sort_modified: "更新日時",
    grid_sort_size: "サイズ",
    grid_sort_asc_tip: "昇順（クリックで降順）",
    grid_sort_desc_tip: "降順（クリックで昇順）",
    open_cubism_dialog_title: "Live2DCubismCore ライブラリを選択",
    drop_hint: ".p2lrt / .model3.json / .moc3 / .zip をここにドロップ",
    loading_prefix: "読み込み中",
    load_failed_prefix: "読み込み失敗",

    bg_dark: "ダーク",
    bg_light: "ライト",
    bg_checker: "グリッド",
    bg_clear: "透過デスクトップ",
    bg_menu_header: "キャンバス背景",
    bg_tip: "キャンバス背景",

    fit_tip: "視点をリセット (R)",
    topmost_tip: "常に最前面に表示 (T)",
    panel_tip: "パラメータ・モーションパネル切替 (Tab)",
    close: "閉じる",
    clear_search_tip: "検索をクリア",

    play_pause_tip: "再生 / 一時停止 (Space)",
    none: "なし",
    stop_rest_pose: "停止 / 初期ポーズ",
    speed_tip: "再生速度を切替",
    loop_tag: "ループ",

    tab_params: "パラメータ",
    tab_motion: "モーション",
    tab_options: "設定",

    no_model: "モデルが読み込まれていません。",
    search_params: "パラメータを検索...",
    reset_all_tip: "すべて既定値に戻し上書きを解除",
    double_click_reset_tip: "ダブルクリックで既定値に戻す",
    right_click_key_tip: "右クリックでキー点を選択",
    release_override: "リセット / アニメへ戻す",
    group_default: "グループ",

    expressions: "表情",
    default_expr: "既定",
    motion_clips: "モーションクリップ",
    no_clips: "内蔵モーションがありません。",

    section_simulation: "プレビュー・物理",
    physics: "物理演算",
    auto_blink: "自動まばたき",
    breathing: "呼吸",
    cursor_gaze: "カーソル追従",
    advanced_sim: "高度なスキニング / クロス",
    opacity: "不透明度",

    section_appearance: "外観",
    theme_label: "テーマ",
    theme_dark: "ダーク",
    theme_light: "ライト",
    language_label: "言語",
    show_fps_opt: "FPS 表示 (F)",

    section_window: "ウィンドウ・透過表示",
    transparent_window_opt: "透過デスクトップ (D)",
    topmost_opt: "常に最前面 (T)",
    drag_hint_transparent: "透過時：左ドラッグでウィンドウ移動、右/中ドラッグでモデル移動、ホイールで拡大縮小",

    section_runtime: "ランタイム",
    cubism_ready_prefix: "Cubism Core",
    cubism_not_configured: "Cubism Core: 未設定（.p2lrt は利用可能）",
    cubism_optional_hint: ".p2lrt 対応済 · Cubism Core 任意",
    locate_cubism: "Cubism Core を指定...",
    cubism_loaded_suffix: "読み込み済",

    section_shortcuts: "ショートカット",
    sc_open: "モデルを開く",
    sc_browse_folder: "フォルダ一覧表示",
    sc_toggle_grid: "グリッド表示切替",
    sc_fps: "FPS 表示切替",
    sc_play: "再生 / 一時停止",
    sc_panel: "パネル切替",
    sc_transparent: "透過デスクトップ",
    sc_topmost: "常に最前面",
    sc_reset: "視点リセット",
    sc_esc: "透過終了 / パネルを閉じる",
};

const KO: Strings = Strings {
    app_title: "p2l-player",
    open_tip: "모델 열기 (O)",
    open_model: "모델 열기...",
    open_dialog_title: "Live2D / p2lrt 모델 열기",
    browse_folder_tip: "폴더 재귀 일괄 보기 (B)",
    browse_folder: "폴더 일괄 보기...",
    browse_folder_dialog_title: "모델을 검색할 폴더 선택",
    toggle_grid_tip: "타일 그리드 / 단일 보기 전환 (G)",
    grid_search_hint: "모델 이름 또는 경로 필터...",
    grid_scanning: "스캔 중",
    grid_models_unit: "개 모델",
    grid_empty_dir: "지원되는 모델을 찾을 수 없습니다 (.p2lrt / .model3.json / .moc3)",
    grid_click_open_tip: "클릭하여 단일 미리보기 열기",
    grid_tile_loading: "불러오는 중...",
    grid_tile_failed: "실패",
    grid_choose_folder: "폴더",
    grid_back_single: "단일 보기",
    grid_cols_unit: "열",
    grid_cols_tip: "열 수 (4–20 또는 Ctrl+휠)",
    grid_filter: "필터",
    grid_filter_format: "형식",
    grid_filter_folder: "하위 폴더",
    grid_filter_all_folders: "전체 폴더",
    grid_filter_status: "로드 상태",
    grid_status_all: "전체",
    grid_status_loaded: "로드됨",
    grid_status_failed: "실패",
    grid_filter_reset: "필터 초기화",
    grid_search_syntax_hint: "팁: 공백=AND, -단어=제외",
    grid_sort_name: "이름",
    grid_sort_path: "폴더",
    grid_sort_kind: "형식",
    grid_sort_modified: "수정일",
    grid_sort_size: "크기",
    grid_sort_asc_tip: "오름차순 (클릭하여 내림차순)",
    grid_sort_desc_tip: "내림차순 (클릭하여 오름차순)",
    open_cubism_dialog_title: "Live2DCubismCore 라이브러리 선택",
    drop_hint: ".p2lrt, .model3.json, .moc3 또는 .zip 파일을 여기에 드롭하세요",
    loading_prefix: "불러오는 중",
    load_failed_prefix: "불러오기 실패",

    bg_dark: "다크",
    bg_light: "라이트",
    bg_checker: "격자",
    bg_clear: "투명 데스크톱",
    bg_menu_header: "캔버스 배경",
    bg_tip: "캔버스 배경",

    fit_tip: "보기 초기화 (R)",
    topmost_tip: "항상 위에 표시 (T)",
    panel_tip: "파라미터 및 모션 패널 토글 (Tab)",
    close: "닫기",
    clear_search_tip: "검색 지우기",

    play_pause_tip: "재생 / 일시정지 (Space)",
    none: "없음",
    stop_rest_pose: "정지 / 기본 포즈",
    speed_tip: "재생 속도 전환",
    loop_tag: "반복",

    tab_params: "파라미터",
    tab_motion: "모션",
    tab_options: "옵션",

    no_model: "불러온 모델이 없습니다.",
    search_params: "파라미터 검색...",
    reset_all_tip: "모든 파라미터 초기화 및 덮어쓰기 해제",
    double_click_reset_tip: "더블 클릭하여 초기화",
    right_click_key_tip: "우클릭으로 키 포인트 선택",
    release_override: "초기화 / 애니메이션 복귀",
    group_default: "그룹",

    expressions: "표정",
    default_expr: "기본",
    motion_clips: "모션 클립",
    no_clips: "내장된 모션 클립이 없습니다.",

    section_simulation: "프리뷰 및 시뮬레이션",
    physics: "물리 연산",
    auto_blink: "자동 눈 깜빡임",
    breathing: "호흡",
    cursor_gaze: "시선 추적",
    advanced_sim: "고급 스키닝 / 천 시뮬레이션",
    opacity: "불투명도",

    section_appearance: "화면 테마",
    theme_label: "테마",
    theme_dark: "다크",
    theme_light: "라이트",
    language_label: "언어",
    show_fps_opt: "FPS 표시 (F)",

    section_window: "창 및 투명 데스크톱",
    transparent_window_opt: "투명 데스크톱 (D)",
    topmost_opt: "항상 위 (T)",
    drag_hint_transparent: "투명 모드: 좌클릭 드래그로 창 이동, 우/휠클릭 드래그로 모델 이동, 휠로 확대/축소",

    section_runtime: "런타임",
    cubism_ready_prefix: "Cubism Core",
    cubism_not_configured: "Cubism Core: 미설정 (.p2lrt 바로 사용 가능)",
    cubism_optional_hint: ".p2lrt 준비됨 · Cubism Core 선택 사항",
    locate_cubism: "Cubism Core 지정...",
    cubism_loaded_suffix: "로드됨",

    section_shortcuts: "단축키",
    sc_open: "모델 열기",
    sc_browse_folder: "폴더 일괄 보기",
    sc_toggle_grid: "그리드 보기 전환",
    sc_fps: "FPS 표시 전환",
    sc_play: "재생 / 일시정지",
    sc_panel: "패널 토글",
    sc_transparent: "투명 데스크톱",
    sc_topmost: "항상 위",
    sc_reset: "보기 초기화",
    sc_esc: "투명 종료 / 패널 닫기",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tag_maps_all_four_languages() {
        assert_eq!(Language::from_locale_tag("zh-CN"), Language::ZhCn);
        assert_eq!(Language::from_locale_tag("zh_TW.UTF-8"), Language::ZhCn);
        assert_eq!(Language::from_locale_tag("ja-JP"), Language::Ja);
        assert_eq!(Language::from_locale_tag("ko_KR.UTF-8"), Language::Ko);
        assert_eq!(Language::from_locale_tag("en-US"), Language::En);
        assert_eq!(Language::from_locale_tag("fr-FR"), Language::En);
    }
}
