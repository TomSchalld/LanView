//! Menu-bar translations. The language comes from the macOS preferred-language list
//! (falling back to `LANG`); `LANVIEW_LANG=de` overrides it. Unknown languages use English.
//! The viewer page and the Help page carry their own copies of these words, so keep the
//! menu-item names used in `help.html` in sync with this table.

use std::{process::Command, sync::OnceLock};

/// Column order of every row in `TABLE`.
const LANGS: [&str; 11] = ["en", "zh", "hi", "es", "fr", "ar", "pt", "uk", "ja", "de", "cs"];

fn lang_index() -> usize {
    static IDX: OnceLock<usize> = OnceLock::new();
    *IDX.get_or_init(|| {
        let tag = std::env::var("LANVIEW_LANG").ok().or_else(system_language).unwrap_or_default();
        let primary = tag.split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
        LANGS.iter().position(|l| *l == primary).unwrap_or(0)
    })
}

/// First entry of `defaults read -g AppleLanguages`, e.g. `"de-DE"`, else `$LANG`.
fn system_language() -> Option<String> {
    let out = Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLanguages"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.split('"').nth(1).map(str::to_string);
    first.or_else(|| std::env::var("LANG").ok())
}

/// Translated text for `key`; the key itself if it is unknown (caught by the unit test).
pub fn tr(key: &str) -> &'static str {
    TABLE.iter().find(|(k, _)| *k == key).map(|(_, v)| v[lang_index()]).unwrap_or("?")
}

/// `tr(key)` with `{0}` replaced.
pub fn trf(key: &str, arg: &str) -> String {
    tr(key).replace("{0}", arg)
}

//            en                zh      hi      es      fr      ar      pt      uk      ja      de      cs
const TABLE: &[(&str, [&str; 11])] = &[
    ("starting", ["Starting…", "正在启动…", "शुरू हो रहा है…", "Iniciando…", "Démarrage…", "جارٍ البدء…", "Iniciando…", "Запуск…", "起動中…", "Wird gestartet …", "Spouštění…"]),
    ("pin", ["Pairing PIN: {0}", "配对 PIN:{0}", "पेयरिंग PIN: {0}", "PIN de emparejamiento: {0}", "Code PIN d’appairage : {0}", "رمز الاقتران: {0}", "PIN de pareamento: {0}", "PIN для з’єднання: {0}", "ペアリング PIN:{0}", "Kopplungs-PIN: {0}", "Párovací PIN: {0}"]),
    ("copy", ["Copy PIN", "复制 PIN", "PIN कॉपी करें", "Copiar PIN", "Copier le code PIN", "نسخ الرمز", "Copiar PIN", "Копіювати PIN", "PIN をコピー", "PIN kopieren", "Kopírovat PIN"]),
    ("new", ["Generate new PIN", "生成新 PIN", "नया PIN बनाएँ", "Generar PIN nuevo", "Générer un nouveau code PIN", "إنشاء رمز جديد", "Gerar novo PIN", "Створити новий PIN", "新しい PIN を生成", "Neue PIN erzeugen", "Vygenerovat nový PIN"]),
    ("pause", ["Pause sharing", "暂停共享", "साझाकरण रोकें", "Pausar uso compartido", "Suspendre le partage", "إيقاف المشاركة مؤقتًا", "Pausar compartilhamento", "Призупинити спільний доступ", "共有を一時停止", "Freigabe pausieren", "Pozastavit sdílení"]),
    ("resume", ["Resume sharing", "恢复共享", "साझाकरण फिर शुरू करें", "Reanudar uso compartido", "Reprendre le partage", "استئناف المشاركة", "Retomar compartilhamento", "Відновити спільний доступ", "共有を再開", "Freigabe fortsetzen", "Obnovit sdílení"]),
    ("port", ["Change port…", "更改端口…", "पोर्ट बदलें…", "Cambiar puerto…", "Changer le port…", "تغيير المنفذ…", "Alterar porta…", "Змінити порт…", "ポートを変更…", "Port ändern …", "Změnit port…"]),
    ("port_fixed", ["Change port… (fixed by command line)", "更改端口…(由命令行固定)", "पोर्ट बदलें… (कमांड लाइन द्वारा तय)", "Cambiar puerto… (fijado por línea de comandos)", "Changer le port… (imposé par la ligne de commande)", "تغيير المنفذ… (محدد من سطر الأوامر)", "Alterar porta… (definida pela linha de comando)", "Змінити порт… (задано командним рядком)", "ポートを変更…(コマンドラインで固定)", "Port ändern … (per Befehlszeile festgelegt)", "Změnit port… (určeno příkazovým řádkem)"]),
    ("acc", ["Accessibility (input)", "辅助功能(输入)", "एक्सेसिबिलिटी (इनपुट)", "Accesibilidad (entrada)", "Accessibilité (saisie)", "تسهيلات الاستخدام (الإدخال)", "Acessibilidade (entrada)", "Універсальний доступ (введення)", "アクセシビリティ(入力)", "Bedienungshilfen (Eingabe)", "Zpřístupnění (vstup)"]),
    ("scr", ["Screen Recording", "屏幕录制", "स्क्रीन रिकॉर्डिंग", "Grabación de pantalla", "Enregistrement d’écran", "تسجيل الشاشة", "Gravação de tela", "Запис екрана", "画面収録", "Bildschirmaufnahme", "Záznam obrazovky"]),
    ("grant", [" — click to grant", " — 点击授权", " — अनुमति देने के लिए क्लिक करें", " — haz clic para conceder", " — cliquez pour autoriser", " — انقر للسماح", " — clique para permitir", " — натисніть, щоб дозволити", " — クリックして許可", " — zum Erlauben klicken", " — kliknutím povolíte"]),
    ("dir", ["Open data folder", "打开数据文件夹", "डेटा फ़ोल्डर खोलें", "Abrir carpeta de datos", "Ouvrir le dossier de données", "فتح مجلد البيانات", "Abrir pasta de dados", "Відкрити теку з даними", "データフォルダを開く", "Datenordner öffnen", "Otevřít složku s daty"]),
    ("help", ["Help", "帮助", "सहायता", "Ayuda", "Aide", "مساعدة", "Ajuda", "Довідка", "ヘルプ", "Hilfe", "Nápověda"]),
    ("lic", ["Open-source licenses", "开源许可证", "ओपन-सोर्स लाइसेंस", "Licencias de código abierto", "Licences open source", "تراخيص المصدر المفتوح", "Licenças de código aberto", "Ліцензії з відкритим кодом", "オープンソースライセンス", "Open-Source-Lizenzen", "Licence open source"]),
    ("about", ["About LanView", "关于 LanView", "LanView के बारे में", "Acerca de LanView", "À propos de LanView", "حول LanView", "Sobre o LanView", "Про LanView", "LanView について", "Über LanView", "O aplikaci LanView"]),
    ("about_desc", ["View and control this Mac from a browser on your local network.", "在本地网络中通过浏览器查看和控制这台 Mac。", "अपने स्थानीय नेटवर्क के ब्राउज़र से इस Mac को देखें और नियंत्रित करें।", "Mira y controla este Mac desde un navegador de tu red local.", "Affichez et contrôlez ce Mac depuis un navigateur de votre réseau local.", "اعرض هذا الجهاز Mac وتحكّم به من متصفح على شبكتك المحلية.", "Veja e controle este Mac a partir de um navegador na sua rede local.", "Переглядайте й керуйте цим Mac із браузера у вашій локальній мережі.", "ローカルネットワーク上のブラウザからこの Mac を表示して操作します。", "Diesen Mac von einem Browser im lokalen Netzwerk aus ansehen und steuern.", "Zobrazujte a ovládejte tento Mac z prohlížeče v místní síti."]),
    ("quit", ["Quit", "退出", "बाहर निकलें", "Salir", "Quitter", "إنهاء", "Sair", "Вийти", "終了", "Beenden", "Ukončit"]),
    ("listening", ["Listening on port {0}", "正在监听端口 {0}", "पोर्ट {0} पर सुन रहा है", "Escuchando en el puerto {0}", "À l’écoute sur le port {0}", "يستمع على المنفذ {0}", "Escutando na porta {0}", "Очікує на порту {0}", "ポート {0} で待機中", "Lauscht auf Port {0}", "Naslouchá na portu {0}"]),
    ("notlisten", ["Not listening: {0}", "未在监听:{0}", "सुन नहीं रहा: {0}", "Sin escuchar: {0}", "Pas à l’écoute : {0}", "لا يستمع: {0}", "Não está escutando: {0}", "Не очікує: {0}", "待機していません:{0}", "Lauscht nicht: {0}", "Nenaslouchá: {0}"]),
    ("paused", ["Paused — not listening", "已暂停 — 未在监听", "रुका हुआ — सुन नहीं रहा", "En pausa — sin escuchar", "En pause — pas à l’écoute", "متوقف مؤقتًا — لا يستمع", "Pausado — não está escutando", "Призупинено — не очікує", "一時停止中 — 待機していません", "Pausiert — lauscht nicht", "Pozastaveno — nenaslouchá"]),
    ("port_prompt", ["Port to listen on (1024–65535). Any connected viewer is disconnected.", "要监听的端口(1024–65535)。已连接的查看器将被断开。", "सुनने के लिए पोर्ट (1024–65535)। जुड़े हुए सभी व्यूअर डिस्कनेक्ट हो जाएँगे।", "Puerto de escucha (1024–65535). Se desconectará cualquier visor conectado.", "Port d’écoute (1024–65535). Tout visualiseur connecté sera déconnecté.", "المنفذ المطلوب الاستماع عليه (1024–65535). سيتم قطع اتصال أي عارض متصل.", "Porta de escuta (1024–65535). Qualquer visualizador conectado será desconectado.", "Порт для прослуховування (1024–65535). Усіх підключених глядачів буде відключено.", "待機するポート(1024–65535)。接続中のビューアは切断されます。", "Port zum Lauschen (1024–65535). Verbundene Viewer werden getrennt.", "Port, na kterém se naslouchá (1024–65535). Připojení prohlížeči budou odpojeni."]),
    ("bad_port", ["Invalid port", "端口无效", "अमान्य पोर्ट", "Puerto no válido", "Port invalide", "منفذ غير صالح", "Porta inválida", "Недійсний порт", "無効なポート", "Ungültiger Port", "Neplatný port"]),
    ("bad_port_msg", ["Enter a number between 1024 and 65535.", "请输入 1024 到 65535 之间的数字。", "1024 और 65535 के बीच कोई संख्या दर्ज करें।", "Introduce un número entre 1024 y 65535.", "Saisissez un nombre entre 1024 et 65535.", "أدخل رقمًا بين 1024 و65535.", "Digite um número entre 1024 e 65535.", "Введіть число від 1024 до 65535.", "1024 から 65535 の数値を入力してください。", "Geben Sie eine Zahl zwischen 1024 und 65535 ein.", "Zadejte číslo mezi 1024 a 65535."]),
    ("no_resume", ["Cannot resume sharing", "无法恢复共享", "साझाकरण फिर शुरू नहीं हो सका", "No se puede reanudar el uso compartido", "Impossible de reprendre le partage", "تعذّر استئناف المشاركة", "Não foi possível retomar o compartilhamento", "Не вдалося відновити спільний доступ", "共有を再開できません", "Freigabe kann nicht fortgesetzt werden", "Sdílení nelze obnovit"]),
    ("no_change", ["Cannot change port", "无法更改端口", "पोर्ट नहीं बदला जा सका", "No se puede cambiar el puerto", "Impossible de changer le port", "تعذّر تغيير المنفذ", "Não foi possível alterar a porta", "Не вдалося змінити порт", "ポートを変更できません", "Port kann nicht geändert werden", "Port nelze změnit"]),
    ("not_saved", ["Port changed, but not saved", "端口已更改,但未保存", "पोर्ट बदला गया, पर सहेजा नहीं गया", "Puerto cambiado, pero no guardado", "Port modifié, mais non enregistré", "تم تغيير المنفذ لكن لم يُحفظ", "Porta alterada, mas não salva", "Порт змінено, але не збережено", "ポートを変更しましたが、保存されませんでした", "Port geändert, aber nicht gespeichert", "Port byl změněn, ale neuložen"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cell_is_filled_and_placeholders_match() {
        for (key, row) in TABLE {
            for (i, s) in row.iter().enumerate() {
                assert!(!s.is_empty(), "{key}/{} empty", LANGS[i]);
                assert_eq!(s.contains("{0}"), row[0].contains("{0}"), "{key}/{} placeholder", LANGS[i]);
            }
        }
    }
}
