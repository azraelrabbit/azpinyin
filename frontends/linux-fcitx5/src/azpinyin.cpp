#include "ipc_client.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <functional>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/event.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/action.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/statusarea.h>
#include <fcitx/text.h>
#include <fcitx/userinterfacemanager.h>

namespace azpinyin {

namespace {

// Matches `azpinyin_proto::vkey::*` strictly.
constexpr uint16_t VK_UNKNOWN = 0x00;
constexpr uint16_t VK_BACKSPACE = 0x08;
constexpr uint16_t VK_TAB = 0x09;
constexpr uint16_t VK_ENTER = 0x0D;
constexpr uint16_t VK_CAPS_LOCK = 0x14;
constexpr uint16_t VK_ESCAPE = 0x1B;
constexpr uint16_t VK_SPACE = 0x20;
constexpr uint16_t VK_PAGE_UP = 0x21;
constexpr uint16_t VK_PAGE_DOWN = 0x22;
constexpr uint16_t VK_END = 0x23;
constexpr uint16_t VK_HOME = 0x24;
constexpr uint16_t VK_LEFT = 0x25;
constexpr uint16_t VK_UP = 0x26;
constexpr uint16_t VK_RIGHT = 0x27;
constexpr uint16_t VK_DOWN = 0x28;
constexpr uint16_t VK_DELETE = 0x2E;
constexpr uint16_t VK_LSHIFT = 0xA0;
constexpr uint16_t VK_RSHIFT = 0xA1;
constexpr uint16_t VK_LCTRL = 0xA2;
constexpr uint16_t VK_RCTRL = 0xA3;
constexpr uint16_t VK_OEM_PLUS = 0xBB;
constexpr uint16_t VK_OEM_COMMA = 0xBC;
constexpr uint16_t VK_OEM_MINUS = 0xBD;
constexpr uint16_t VK_OEM_PERIOD = 0xBE;
constexpr uint16_t VK_OEM_4 = 0xDB; // '['
constexpr uint16_t VK_OEM_6 = 0xDD; // ']'

constexpr uint8_t MOD_CTRL = 1 << 0;
constexpr uint8_t MOD_SHIFT = 1 << 1;
constexpr uint8_t MOD_ALT = 1 << 2;
constexpr uint8_t MOD_META = 1 << 3;

uint64_t fnv1a64(const uint8_t *data, size_t len) {
    uint64_t hash = 0xcbf29ce484222325ULL;
    for (size_t i = 0; i < len; ++i) {
        hash ^= data[i];
        hash *= 0x100000001b3ULL;
    }
    return hash;
}

std::string normalizeAppId(const std::string &program) {
    if (program.empty()) {
        return "unknown";
    }
    size_t slash = program.find_last_of('/');
    std::string base = (slash == std::string::npos) ? program : program.substr(slash + 1);
    if (base.empty()) {
        return "unknown";
    }
    std::transform(base.begin(), base.end(), base.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
    });
    return base;
}

/// Strictly whitelist Ctrl | Shift | Alt | Super so NumLock/CapsLock/ScrollLock
/// dirty bits on X11/Wayland can never break shortcuts or Shift-tap detection.
uint8_t encodeModifiers(fcitx::KeyStates states) {
    uint8_t m = 0;
    if (states.test(fcitx::KeyState::Ctrl)) {
        m |= MOD_CTRL;
    }
    if (states.test(fcitx::KeyState::Shift)) {
        m |= MOD_SHIFT;
    }
    if (states.test(fcitx::KeyState::Alt)) {
        m |= MOD_ALT;
    }
    if (states.test(fcitx::KeyState::Super)) {
        m |= MOD_META;
    }
    return m;
}

bool isPrintableScalar(uint32_t cp) {
    // Reject C0/DEL, C1 controls, and XKB dead/ISO keys / PUA control ranges
    if (cp < 0x20 || cp == 0x7F) {
        return false;
    }
    if (cp >= 0x80 && cp <= 0x9F) {
        return false;
    }
    if (cp >= 0xF700 && cp <= 0xF8FF) {
        return false;
    }
    return true;
}

bool isDeadKey(fcitx::KeySym sym) {
    uint32_t v = static_cast<uint32_t>(sym);
    return v >= 0xFE50 && v <= 0xFE6F;
}

bool isShiftSym(fcitx::KeySym sym) {
    return sym == FcitxKey_Shift_L || sym == FcitxKey_Shift_R;
}

bool isCtrlSym(fcitx::KeySym sym) {
    return sym == FcitxKey_Control_L || sym == FcitxKey_Control_R;
}

bool isAnyModifierSym(fcitx::KeySym sym) {
    return isShiftSym(sym) || isCtrlSym(sym) || sym == FcitxKey_Alt_L || sym == FcitxKey_Alt_R ||
           sym == FcitxKey_Super_L || sym == FcitxKey_Super_R || sym == FcitxKey_Meta_L ||
           sym == FcitxKey_Meta_R || sym == FcitxKey_ISO_Level3_Shift;
}

/// Physical control/navigation key channel ONLY (matches `c03ed48` contract).
/// Unlisted keys return `VK_UNKNOWN` (0) and travel purely through the Unicode `ch` channel.
uint16_t mapKeySymToVKey(fcitx::KeySym sym, fcitx::KeySym raw_sym, uint8_t mods) {
    switch (sym) {
    case FcitxKey_BackSpace:
        return VK_BACKSPACE;
    case FcitxKey_Tab:
    case FcitxKey_ISO_Left_Tab:
        return VK_TAB;
    case FcitxKey_Return:
    case FcitxKey_KP_Enter:
        return VK_ENTER;
    case FcitxKey_Caps_Lock:
        return VK_CAPS_LOCK;
    case FcitxKey_Escape:
        return VK_ESCAPE;
    case FcitxKey_space:
    case FcitxKey_KP_Space:
        return VK_SPACE;
    case FcitxKey_Page_Up:
    case FcitxKey_KP_Page_Up:
        return VK_PAGE_UP;
    case FcitxKey_Page_Down:
    case FcitxKey_KP_Page_Down:
        return VK_PAGE_DOWN;
    case FcitxKey_End:
    case FcitxKey_KP_End:
        return VK_END;
    case FcitxKey_Home:
    case FcitxKey_KP_Home:
        return VK_HOME;
    case FcitxKey_Left:
    case FcitxKey_KP_Left:
        return VK_LEFT;
    case FcitxKey_Up:
    case FcitxKey_KP_Up:
        return VK_UP;
    case FcitxKey_Right:
    case FcitxKey_KP_Right:
        return VK_RIGHT;
    case FcitxKey_Down:
    case FcitxKey_KP_Down:
        return VK_DOWN;
    case FcitxKey_Delete:
    case FcitxKey_KP_Delete:
        return VK_DELETE;
    case FcitxKey_Shift_L:
        return VK_LSHIFT;
    case FcitxKey_Shift_R:
        return VK_RSHIFT;
    case FcitxKey_Control_L:
        return VK_LCTRL;
    case FcitxKey_Control_R:
        return VK_RCTRL;
    case FcitxKey_comma:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_COMMA;
    case FcitxKey_period:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_PERIOD;
    case FcitxKey_minus:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_MINUS;
    case FcitxKey_equal:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_PLUS;
    case FcitxKey_bracketleft:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_4;
    case FcitxKey_bracketright:
        return (mods & MOD_SHIFT) ? VK_UNKNOWN : VK_OEM_6;
    default:
        break;
    }

    // For Ctrl/Alt/Meta shortcuts (e.g. Ctrl+Shift+F, Ctrl+.), resolve physical A-Z / 0-9 / punct from rawKey.
    if (mods & (MOD_CTRL | MOD_ALT | MOD_META)) {
        fcitx::KeySym s = (raw_sym != FcitxKey_None) ? raw_sym : sym;
        if (s >= FcitxKey_a && s <= FcitxKey_z) {
            return static_cast<uint16_t>(0x41 + (s - FcitxKey_a));
        }
        if (s >= FcitxKey_A && s <= FcitxKey_Z) {
            return static_cast<uint16_t>(0x41 + (s - FcitxKey_A));
        }
        if (s >= FcitxKey_0 && s <= FcitxKey_9) {
            return static_cast<uint16_t>(0x30 + (s - FcitxKey_0));
        }
        if (s == FcitxKey_period) {
            return VK_OEM_PERIOD;
        }
        if (s == FcitxKey_comma) {
            return VK_OEM_COMMA;
        }
        if (s == FcitxKey_minus) {
            return VK_OEM_MINUS;
        }
        if (s == FcitxKey_equal) {
            return VK_OEM_PLUS;
        }
        if (s == FcitxKey_bracketleft) {
            return VK_OEM_4;
        }
        if (s == FcitxKey_bracketright) {
            return VK_OEM_6;
        }
    }
    return VK_UNKNOWN;
}

uint32_t resolveKeyChar(fcitx::KeySym sym, fcitx::KeySym raw_sym, uint8_t mods) {
    if (isDeadKey(sym) || isAnyModifierSym(sym)) {
        return 0;
    }
    // Map numpad digits explicitly so V-mode / candidate selection works with numpad.
    if (sym >= FcitxKey_KP_0 && sym <= FcitxKey_KP_9) {
        return static_cast<uint32_t>('0' + (sym - FcitxKey_KP_0));
    }
    uint32_t cp = fcitx::Key::keySymToUnicode(sym);
    if (cp == 0 && (mods & MOD_CTRL) && raw_sym != FcitxKey_None) {
        cp = fcitx::Key::keySymToUnicode(raw_sym);
    }
    return isPrintableScalar(cp) ? cp : 0;
}

/// Extract at most 12 Unicode code points immediately preceding `cursor` in `SurroundingText`.
/// Strictly walks UTF-8 codepoint boundaries (never slices raw bytes) and strips before sentence breakers.
std::string extractPrecedingContext(fcitx::InputContext *ic) {
    if (!ic || !ic->capabilityFlags().test(fcitx::CapabilityFlag::SurroundingText)) {
        return {};
    }
    const auto &st = ic->surroundingText();
    if (!st.isValid()) {
        return {};
    }
    const std::string &text = st.text();
    if (text.empty()) {
        return {};
    }
    uint32_t cursor_chars = st.cursor();
    if (cursor_chars == 0) {
        return {};
    }
    size_t total_chars = fcitx::utf8::lengthValidated(text);
    if (total_chars == fcitx::utf8::INVALID_LENGTH) {
        return {};
    }
    size_t clamped_cursor = std::min<size_t>(cursor_chars, total_chars);
    size_t start_char = (clamped_cursor > 12) ? (clamped_cursor - 12) : 0;

    const char *start_ptr = fcitx::utf8::nextNChar(text.c_str(), start_char);
    const char *end_ptr = fcitx::utf8::nextNChar(start_ptr, clamped_cursor - start_char);
    std::string slice(start_ptr, static_cast<size_t>(end_ptr - start_ptr));

    // Trim at sentence/line breakers so unrelated previous sentences never pollute context.
    static const std::array<const char *, 15> kBreakers = {
        "\r", "\n", "\t", "。", "！", "？", "，", "；", "：", ".", "!", "?", ",", ";", ":",
    };
    size_t cut = 0;
    for (const char *brk : kBreakers) {
        size_t pos = slice.rfind(brk);
        if (pos != std::string::npos) {
            size_t after = pos + std::strlen(brk);
            if (after > cut) {
                cut = after;
            }
        }
    }
    std::string tail = slice.substr(cut);
    while (!tail.empty() && std::isspace(static_cast<unsigned char>(tail.front()))) {
        tail.erase(tail.begin());
    }
    while (!tail.empty() && std::isspace(static_cast<unsigned char>(tail.back()))) {
        tail.pop_back();
    }
    return tail;
}

} // namespace

class AzPinyinEngine;

class AzPinyinCandidateWord final : public fcitx::CandidateWord {
public:
    AzPinyinCandidateWord(
        AzPinyinEngine *engine,
        std::string label,
        const std::string &text,
        const std::string &comment)
        : engine_(engine), label_(std::move(label)) {
        setText(fcitx::Text(text));
        if (!comment.empty()) {
            setComment(fcitx::Text(" " + comment));
        }
    }

    void select(fcitx::InputContext *ic) const override;

private:
    AzPinyinEngine *engine_;
    std::string label_;
};

class AzPinyinCandidateList final : public fcitx::CandidateList,
                                    public fcitx::PageableCandidateList {
public:
    AzPinyinCandidateList(
        AzPinyinEngine *engine,
        fcitx::InputContext *ic,
        const PopupModel &popup,
        fcitx::CandidateLayoutHint layout)
        : engine_(engine),
          ic_(ic),
          highlighted_(popup.highlighted),
          has_prev_(popup.has_prev_page),
          has_next_(popup.has_next_page),
          layout_(layout) {
        setPageable(this);
        labels_.reserve(popup.candidates.size());
        words_.reserve(popup.candidates.size());
        for (const auto &c : popup.candidates) {
            labels_.emplace_back(c.label + ". ");
            words_.push_back(std::make_unique<AzPinyinCandidateWord>(engine_, c.label, c.text, c.comment));
        }
        if (highlighted_ < 0 || highlighted_ >= static_cast<int>(words_.size())) {
            highlighted_ = words_.empty() ? -1 : 0;
        }
    }

    const fcitx::Text &label(int idx) const override {
        return labels_.at(static_cast<size_t>(idx));
    }

    const fcitx::CandidateWord &candidate(int idx) const override {
        return *words_.at(static_cast<size_t>(idx));
    }

    int size() const override {
        return static_cast<int>(words_.size());
    }

    int cursorIndex() const override {
        return highlighted_;
    }

    fcitx::CandidateLayoutHint layoutHint() const override {
        return layout_;
    }

    bool hasPrev() const override {
        return has_prev_;
    }

    bool hasNext() const override {
        return has_next_;
    }

    void prev() override;
    void next() override;

    bool usedNextBefore() const override {
        return used_next_;
    }

private:
    AzPinyinEngine *engine_;
    fcitx::InputContext *ic_;
    std::vector<fcitx::Text> labels_;
    std::vector<std::unique_ptr<AzPinyinCandidateWord>> words_;
    int highlighted_ = -1;
    bool has_prev_ = false;
    bool has_next_ = false;
    bool used_next_ = false;
    fcitx::CandidateLayoutHint layout_ = fcitx::CandidateLayoutHint::Horizontal;
};

class AzPinyinEngine final : public fcitx::InputMethodEngineV2 {
public:
    explicit AzPinyinEngine(fcitx::Instance *instance) : instance_(instance) {
        auto &ui_mgr = instance_->userInterfaceManager();

        lang_action_.setIcon("fcitx-pinyin");
        lang_action_.setShortText("中");
        lang_action_.setLongText("切换中/英文");
        lang_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *ic) {
            if (ipc_.sendLine("TOGGLE_LANG\n", true)) {
                refreshStatusAndShowToast(ic);
            }
        });
        ui_mgr.registerAction("azpinyin-lang", &lang_action_);

        punct_action_.setShortText("英标");
        punct_action_.setLongText("切换中/英文标点 (Ctrl+.)");
        punct_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *ic) {
            if (ipc_.sendLine("TOGGLE_PUNCT\n", true)) {
                refreshStatusAndShowToast(ic);
            }
        });
        ui_mgr.registerAction("azpinyin-punct", &punct_action_);

        trad_action_.setShortText("简");
        trad_action_.setLongText("切换简/繁体中文 (Ctrl+Shift+F)");
        trad_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *ic) {
            if (ipc_.sendLine("TOGGLE_TRAD\n", true)) {
                refreshStatusAndShowToast(ic);
            }
        });
        ui_mgr.registerAction("azpinyin-trad", &trad_action_);

        fullwidth_action_.setShortText("半角");
        fullwidth_action_.setLongText("切换全/半角字符");
        fullwidth_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *ic) {
            if (ipc_.sendLine("TOGGLE_FULLWIDTH\n", true)) {
                refreshStatusAndShowToast(ic);
            }
        });
        ui_mgr.registerAction("azpinyin-fullwidth", &fullwidth_action_);

        settings_action_.setIcon("preferences-system");
        settings_action_.setShortText("设置中心");
        settings_action_.setLongText("打开 azpinyin 设置中心");
        settings_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *) {
            ipc_.sendLine("OPEN_SETTINGS\n", true);
        });
        ui_mgr.registerAction("azpinyin-settings", &settings_action_);

        reload_action_.setIcon("view-refresh");
        reload_action_.setShortText("重载配置");
        reload_action_.setLongText("热重载配置与语言模型");
        reload_action_.connect<fcitx::SimpleAction::Activated>([this](fcitx::InputContext *ic) {
            if (ipc_.sendLine("RELOAD\n", true)) {
                syncLayoutFromDaemon();
                refreshStatus(ic);
            }
        });
        ui_mgr.registerAction("azpinyin-reload", &reload_action_);
    }

    void activate(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) override {
        auto *ic = event.inputContext();
        active_ic_ = ic;
        resetLocalTransientState();

        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &lang_action_);
        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &punct_action_);
        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &trad_action_);
        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &fullwidth_action_);
        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &settings_action_);
        ic->statusArea().addAction(fcitx::StatusGroup::InputMethod, &reload_action_);

        syncFocus(ic);
        syncLayoutFromDaemon();
        refreshStatus(ic);
    }

    void deactivate(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) override {
        clearAndBlur(event.inputContext());
        if (active_ic_ == event.inputContext()) {
            active_ic_ = nullptr;
        }
    }

    void reset(const fcitx::InputMethodEntry &, fcitx::InputContextEvent &event) override {
        // Critical Linux pitfall mitigation: Reset fires on mouse click inside input, JS updates,
        // Electron/Firefox tab switches. NEVER auto-commit uncommitted pinyin; only clear composition.
        clearAndBlur(event.inputContext());
    }

    void keyEvent(const fcitx::InputMethodEntry &, fcitx::KeyEvent &event) override {
        auto *ic = event.inputContext();
        if (!ic) {
            return;
        }

        // Password fields: sync SECURE=1 and pass everything through directly.
        bool is_password = ic->capabilityFlags().test(fcitx::CapabilityFlag::Password);
        bool is_sensitive = is_password || ic->capabilityFlags().test(fcitx::CapabilityFlag::Sensitive);
        if (is_sensitive != last_secure_) {
            last_secure_ = is_sensitive;
            ipc_.sendLine(is_sensitive ? "SECURE\t1\n" : "SECURE\t0\n", false);
        }
        if (is_password) {
            return;
        }

        if (active_ic_ != ic) {
            active_ic_ = ic;
            syncFocus(ic);
        }

        const fcitx::Key key = event.key();
        const fcitx::Key raw_key = event.rawKey();
        const fcitx::KeySym sym = key.sym();
        const uint8_t mods = encodeModifiers(key.states());

        // 1) Handle modifier-only press/release cleanly for solo Shift / Ctrl / Ctrl+Shift toggle.
        if (isAnyModifierSym(sym)) {
            handleModifierEvent(ic, event, sym, mods);
            return;
        }

        // Any non-modifier key press immediately cancels any armed modifier tap/chord.
        if (!event.isRelease()) {
            tap_mod_vk_ = 0;
            ctrl_shift_armed_ = false;
            if (mods != 0) {
                suppress_solo_until_empty_ = true;
            }
        } else {
            // Only modifier releases are handled; regular key releases pass through untouched.
            return;
        }

        if (isDeadKey(sym)) {
            return;
        }

        uint16_t vkey = mapKeySymToVKey(sym, raw_key.sym(), mods);
        uint32_t cp = resolveKeyChar(sym, raw_key.sym(), mods);
        if (vkey == VK_UNKNOWN && cp == 0) {
            return;
        }

        // Passive, zero-cost SurroundingText sync ONLY right before starting a composition or
        // on digit-adjacent punctuation in Chinese punctuation mode (avoids preedit contamination).
        if (!is_composing_) {
            bool looks_like_pinyin = (mods == 0 && cp >= 'a' && cp <= 'z');
            bool looks_like_digit_punct =
                (mods == 0 && (cp == '.' || cp == ':' || cp == ',' || cp == '/') &&
                 cached_status_.chinese && cached_status_.chinese_punct);
            if (looks_like_pinyin || looks_like_digit_punct) {
                std::string ctx = extractPrecedingContext(ic);
                if (!ctx.empty()) {
                    ipc_.sendLine("CTX\t" + UnixIpcClient::wireEsc(ctx) + "\n", false);
                }
            }
        }

        if (dispatchKey(ic, vkey, cp, mods, true)) {
            event.filterAndAccept();
        }
    }

    std::string subMode(const fcitx::InputMethodEntry &, fcitx::InputContext &) override {
        return currentSubModeText();
    }

    std::string subModeLabelImpl(const fcitx::InputMethodEntry &, fcitx::InputContext &) override {
        return currentSubModeText();
    }

    void selectCandidateByLabel(fcitx::InputContext *ic, const std::string &label) {
        if (!ic || label.empty()) {
            return;
        }
        uint32_t cp = static_cast<unsigned char>(label[0]);
        dispatchKey(ic, VK_UNKNOWN, cp, 0, true);
    }

    void pageCandidates(fcitx::InputContext *ic, bool next) {
        if (!ic) {
            return;
        }
        dispatchKey(ic, next ? VK_PAGE_DOWN : VK_PAGE_UP, 0, 0, true);
    }

private:
    std::string currentSubModeText() const {
        if (!cached_status_.chinese) {
            return "英";
        }
        return cached_status_.traditional ? "繁" : "中";
    }

    void resetLocalTransientState() {
        is_composing_ = false;
        tap_mod_vk_ = 0;
        ctrl_shift_armed_ = false;
        suppress_solo_until_empty_ = false;
        toast_timer_.reset();
    }

    void clearAndBlur(fcitx::InputContext *ic) {
        toast_timer_.reset();
        bool was_composing = is_composing_;
        is_composing_ = false;
        tap_mod_vk_ = 0;
        ctrl_shift_armed_ = false;
        suppress_solo_until_empty_ = false;

        if (ic) {
            ic->inputPanel().reset();
            if (was_composing) {
                ic->updatePreedit();
            }
            ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
        }
        ipc_.sendLine("BLUR\n", false);
    }

    void syncFocus(fcitx::InputContext *ic) {
        std::string app_id = normalizeAppId(ic->program());
        auto uuid = ic->uuid();
        uint64_t win_id = fnv1a64(uuid.data(), uuid.size());
        ipc_.sendLine("FOCUS\t" + UnixIpcClient::wireEsc(app_id) + "\t" + std::to_string(win_id) + "\n", true);

        bool is_sensitive = ic->capabilityFlags().test(fcitx::CapabilityFlag::Password) ||
                            ic->capabilityFlags().test(fcitx::CapabilityFlag::Sensitive);
        last_secure_ = is_sensitive;
        ipc_.sendLine(is_sensitive ? "SECURE\t1\n" : "SECURE\t0\n", false);
    }

    void syncLayoutFromDaemon() {
        if (auto layout = ipc_.queryLayout()) {
            layout_hint_ = (*layout == "vertical") ? fcitx::CandidateLayoutHint::Vertical
                                                   : fcitx::CandidateLayoutHint::Horizontal;
        }
    }

    void refreshStatus(fcitx::InputContext *ic) {
        if (auto st = ipc_.queryStatus()) {
            cached_status_ = *st;
            updateActions(ic);
        }
    }

    void refreshStatusAndShowToast(fcitx::InputContext *ic) {
        refreshStatus(ic);
        if (auto popup = ipc_.queryPopup()) {
            if (popup->visible && popup->candidates.empty()) {
                showModeToast(ic, *popup);
            }
        }
    }

    void updateActions(fcitx::InputContext *ic) {
        lang_action_.setShortText(cached_status_.chinese
                                      ? (cached_status_.traditional ? "繁" : "中")
                                      : "英");
        punct_action_.setShortText(cached_status_.chinese_punct ? "中标" : "英标");
        trad_action_.setShortText(cached_status_.traditional ? "繁" : "简");
        fullwidth_action_.setShortText(cached_status_.full_width ? "全角" : "半角");
        if (ic) {
            lang_action_.update(ic);
            punct_action_.update(ic);
            trad_action_.update(ic);
            fullwidth_action_.update(ic);
            ic->updateUserInterface(fcitx::UserInterfaceComponent::StatusArea);
        }
    }

    void handleModifierEvent(
        fcitx::InputContext *ic,
        const fcitx::KeyEvent &event,
        fcitx::KeySym sym,
        uint8_t mods) {
        // Compute effective active modifiers after this key press/release.
        uint8_t bit = 0;
        if (isShiftSym(sym)) {
            bit = MOD_SHIFT;
        } else if (isCtrlSym(sym)) {
            bit = MOD_CTRL;
        } else if (sym == FcitxKey_Alt_L || sym == FcitxKey_Alt_R) {
            bit = MOD_ALT;
        } else if (sym == FcitxKey_Super_L || sym == FcitxKey_Super_R ||
                   sym == FcitxKey_Meta_L || sym == FcitxKey_Meta_R) {
            bit = MOD_META;
        }

        uint8_t active_mods = event.isRelease() ? static_cast<uint8_t>(mods & ~bit)
                                                : static_cast<uint8_t>(mods | bit);
        auto now = std::chrono::steady_clock::now();

        if (active_mods & (MOD_ALT | MOD_META)) {
            tap_mod_vk_ = 0;
            ctrl_shift_armed_ = false;
            suppress_solo_until_empty_ = true;
            return;
        }

        // Detect auto-repeat on a held modifier key (second press while already armed):
        // disarm cleanly so holding Shift/Ctrl never misfires a solo tap on release.
        if (!event.isRelease() &&
            ((isShiftSym(sym) || isCtrlSym(sym)) &&
             (tap_mod_vk_ != 0 && active_mods != (MOD_CTRL | MOD_SHIFT)))) {
            tap_mod_vk_ = 0;
            suppress_solo_until_empty_ = true;
            return;
        }
        if (!event.isRelease() && ctrl_shift_armed_ && active_mods == (MOD_CTRL | MOD_SHIFT)) {
            ctrl_shift_armed_ = false;
            suppress_solo_until_empty_ = true;
            return;
        }

        // 1) Ctrl+Shift solo chord
        if (active_mods == (MOD_CTRL | MOD_SHIFT)) {
            tap_mod_vk_ = 0;
            if (!suppress_solo_until_empty_ && !ctrl_shift_armed_) {
                ctrl_shift_armed_ = true;
                ctrl_shift_time_ = now;
            }
            return;
        }
        if (ctrl_shift_armed_) {
            auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now - ctrl_shift_time_).count();
            ctrl_shift_armed_ = false;
            tap_mod_vk_ = 0;
            suppress_solo_until_empty_ = (active_mods != 0);
            if (ms < 850) {
                dispatchKey(ic, VK_LSHIFT, 0, MOD_CTRL | MOD_SHIFT, false);
            }
            return;
        }

        if (suppress_solo_until_empty_) {
            if (active_mods == 0) {
                suppress_solo_until_empty_ = false;
            }
            tap_mod_vk_ = 0;
            return;
        }

        // 2) Solo Shift / Ctrl tap
        if (isShiftSym(sym) || isCtrlSym(sym)) {
            if (!event.isRelease() && (active_mods == MOD_SHIFT || active_mods == MOD_CTRL)) {
                if (tap_mod_vk_ == 0) {
                    tap_mod_vk_ = (sym == FcitxKey_Shift_R)     ? VK_RSHIFT
                                  : (sym == FcitxKey_Shift_L)   ? VK_LSHIFT
                                  : (sym == FcitxKey_Control_R) ? VK_RCTRL
                                                                : VK_LCTRL;
                    tap_mod_time_ = now;
                }
            } else if (event.isRelease() && active_mods == 0 && tap_mod_vk_ != 0) {
                uint16_t vk = tap_mod_vk_;
                auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now - tap_mod_time_).count();
                tap_mod_vk_ = 0;
                if (ms < 450) {
                    dispatchKey(ic, vk, 0, 0, false);
                }
            } else {
                tap_mod_vk_ = 0;
            }
        }
    }

    bool dispatchKey(
        fcitx::InputContext *ic,
        uint16_t vkey,
        uint32_t cp,
        uint8_t mods,
        bool pressed) {
        auto resp = ipc_.sendKeyWithPopup(vkey, cp, mods, pressed);
        if (!resp) {
            // Daemon offline: fail open cleanly without leaving ghost preedit.
            if (is_composing_) {
                is_composing_ = false;
                ic->inputPanel().reset();
                ic->updatePreedit();
                ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
            }
            return false;
        }

        if (resp->commit_text && !resp->commit_text->empty()) {
            ic->commitString(*resp->commit_text);
        }

        // Sync badge flags opportunistically from popup payload.
        if (!resp->popup.language_badge.empty()) {
            bool next_zh = resp->popup.language_badge.find("英") == std::string::npos;
            bool next_trad = resp->popup.language_badge.find("繁") != std::string::npos;
            bool next_full = resp->popup.language_badge.find("全") != std::string::npos;
            bool next_punct = resp->popup.punct_badge.find("中") != std::string::npos;
            if (next_zh != cached_status_.chinese || next_trad != cached_status_.traditional ||
                next_full != cached_status_.full_width ||
                next_punct != cached_status_.chinese_punct) {
                cached_status_.chinese = next_zh;
                cached_status_.traditional = next_trad;
                cached_status_.full_width = next_full;
                cached_status_.chinese_punct = next_punct;
                updateActions(ic);
            }
        }

        const bool has_preedit = !resp->preedit.empty();
        is_composing_ = has_preedit || (resp->popup.visible && !resp->popup.candidates.empty());

        if (is_composing_) {
            toast_timer_.reset();
            ic->inputPanel().reset();

            fcitx::Text preedit_text;
            preedit_text.append(resp->preedit, fcitx::TextFormatFlag::Underline);
            preedit_text.setCursor(static_cast<int>(resp->preedit.size()));

            if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
                ic->inputPanel().setClientPreedit(preedit_text);
            } else {
                // Fallback for apps without inline preedit (e.g. legacy X11/terminals).
                ic->inputPanel().setPreedit(preedit_text);
            }

            if (!resp->popup.candidates.empty()) {
                ic->inputPanel().setCandidateList(std::make_unique<AzPinyinCandidateList>(
                    this, ic, resp->popup, layout_hint_));
            }
            ic->updatePreedit();
            ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
        } else if (resp->popup.visible && resp->popup.candidates.empty()) {
            // Mode switch toast (e.g. "中 · 英标") rendered natively via Fcitx5 AuxUp!
            showModeToast(ic, resp->popup);
        } else {
            toast_timer_.reset();
            ic->inputPanel().reset();
            ic->updatePreedit();
            ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
        }

        return resp->handled;
    }

    void showModeToast(fcitx::InputContext *ic, const PopupModel &popup) {
        if (!ic) {
            return;
        }
        ic->inputPanel().reset();
        std::string label = popup.language_badge;
        if (!popup.punct_badge.empty()) {
            if (!label.empty()) {
                label += " · ";
            }
            label += popup.punct_badge;
        }
        if (label.empty()) {
            return;
        }
        ic->inputPanel().setAuxUp(fcitx::Text(label));
        ic->updatePreedit();
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);

        auto *target_ic = ic;
        toast_timer_ = instance_->eventLoop().addTimeEvent(
            CLOCK_MONOTONIC,
            fcitx::now(CLOCK_MONOTONIC) + 850000ULL,
            0,
            [this, target_ic](fcitx::EventSourceTime *, uint64_t) {
                toast_timer_.reset();
                if (!is_composing_ && active_ic_ == target_ic && target_ic) {
                    target_ic->inputPanel().reset();
                    target_ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
                }
                return true;
            });
    }

    fcitx::Instance *instance_;
    UnixIpcClient ipc_;
    fcitx::InputContext *active_ic_ = nullptr;
    bool is_composing_ = false;
    bool last_secure_ = false;
    StatusResponse cached_status_{};
    fcitx::CandidateLayoutHint layout_hint_ = fcitx::CandidateLayoutHint::Horizontal;

    // Modifier tap / Ctrl+Shift chord state
    uint16_t tap_mod_vk_ = 0;
    std::chrono::steady_clock::time_point tap_mod_time_{};
    bool ctrl_shift_armed_ = false;
    std::chrono::steady_clock::time_point ctrl_shift_time_{};
    bool suppress_solo_until_empty_ = false;

    std::unique_ptr<fcitx::EventSourceTime> toast_timer_;

    fcitx::SimpleAction lang_action_;
    fcitx::SimpleAction punct_action_;
    fcitx::SimpleAction trad_action_;
    fcitx::SimpleAction fullwidth_action_;
    fcitx::SimpleAction settings_action_;
    fcitx::SimpleAction reload_action_;
};

void AzPinyinCandidateWord::select(fcitx::InputContext *ic) const {
    if (engine_) {
        engine_->selectCandidateByLabel(ic, label_);
    }
}

void AzPinyinCandidateList::prev() {
    if (engine_ && has_prev_) {
        engine_->pageCandidates(ic_, false);
    }
}

void AzPinyinCandidateList::next() {
    if (engine_ && has_next_) {
        used_next_ = true;
        engine_->pageCandidates(ic_, true);
    }
}

class AzPinyinEngineFactory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new AzPinyinEngine(manager->instance());
    }
};

} // namespace azpinyin

FCITX_ADDON_FACTORY(azpinyin::AzPinyinEngineFactory);
