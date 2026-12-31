//! Настоящие ярлыки, папки и реестр, но во временных местах.
use super::*;

fn make_lnk(p: &Path, target: &str, args: &str) {
    com();
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        l.SetPath(PCWSTR(wide(target).as_ptr())).unwrap();
        l.SetArguments(PCWSTR(wide(args).as_ptr())).unwrap();
        l.cast::<IPersistFile>().unwrap().Save(PCWSTR(wide(p).as_ptr()), true).unwrap();
    }
}
fn cfg(p: &str) -> Cfg {
    Cfg { preset: p.into(), ..Default::default() }
}
fn dump(name: &str, v: &[u8]) {
    if let Ok(d) = std::env::var("ICON_OUT") {
        std::fs::write(Path::new(&d).join(format!("{name}.png")), filter::png(v, 256)).unwrap();
    }
}

#[test]
fn round_trip() {
    let root = std::env::temp_dir().join(format!("vitrum-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (desk, pubd) = (root.join("Рабочий стол"), root.join("Public"));
    std::fs::create_dir_all(desk.join("Папка")).unwrap();
    std::fs::create_dir_all(desk.join("Своя")).unwrap();
    std::fs::create_dir_all(&pubd).unwrap();
    let clsid = format!("Software\\VitrumTest{}", std::process::id());
    let env = Env { desktop: Some(desk.clone()), public: Some(pubd.clone()), dir: root.join("данные"), shared: root.join("shared"), clsid: clsid.clone() };

    let note = desk.join("Блокнот.lnk");
    make_lnk(&note, "C:\\Windows\\System32\\notepad.exe", "readme.txt");
    let url = desk.join("Игра.url");
    std::fs::write(&url, "[InternetShortcut]\r\nURL=steam://rungameid/570\r\nIconFile=C:\\Windows\\System32\\shell32.dll\r\nIconIndex=13\r\n").unwrap();
    let own = desk.join("Своя").join("desktop.ini");
    std::fs::write(&own, "[.ShellClassInfo]\r\nIconResource=C:\\Windows\\System32\\shell32.dll,43\r\nInfoTip=привет\r\n").unwrap();
    set_attrs(&own, HIDDEN | SYSTEM);
    set_attrs(&desk.join("Своя"), READONLY);
    std::fs::write(desk.join("файл.txt"), "x").unwrap();
    let common = pubd.join("Общий.lnk");
    make_lnk(&common, "C:\\Windows\\regedit.exe", "");
    let bin = format!("{clsid}\\{}\\DefaultIcon", SYS[0].0);
    reg_set(&bin, "", Some((BIN_EMPTY, REG_EXPAND_SZ.0))).unwrap();
    reg_set(&bin, "empty", Some((BIN_EMPTY, REG_EXPAND_SZ.0))).unwrap();
    reg_set(&bin, "full", Some((BIN_FULL, REG_EXPAND_SZ.0))).unwrap();

    let files = [&note, &url, &own, &common];
    let before: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let looks = |p: &Path| image_of(&p.to_string_lossy()).unwrap();
    let common_was = looks(&common);
    for (n, v) in originals(&env, 9) {
        dump(&format!("orig {n}"), &v);
    }

    let i = apply(&env, Some(cfg("outline"))).unwrap();
    assert!(i.failed.is_empty(), "{:?}", i.failed);
    assert_eq!((i.total, i.done, i.public_total, i.public_done, i.files), (5, 5, 1, 0, 1));
    assert_eq!(std::fs::read(&common).unwrap(), before[3], "общий ярлык без разрешения не трогаем");
    // Ярлык по-прежнему ведёт туда же.
    let (l, _) = link(&note.to_string_lossy(), STGM_READ).unwrap();
    let mut b = [0u16; 512];
    unsafe { l.GetArguments(&mut b).unwrap() };
    assert_eq!(text(&b), "readme.txt");
    // Windows действительно показывает нашу картинку: белую и пустую внутри.
    assert!(!env.dir.to_string_lossy().is_ascii() && env.ico().starts_with(&env.shared));
    for (n, p) in [("ярлык", note.clone()), ("ссылка", url.clone()), ("папка", desk.join("Папка"))] {
        let v = looks(&p);
        dump(&format!("outline {n}"), &v);
        let vis: Vec<_> = v.chunks(4).filter(|c| c[3] > 128).collect();
        assert!(!vis.is_empty() && vis.len() < 256 * 256 / 2, "{n}");
        assert!(vis.iter().all(|c| c[0] > 240 && c[1] > 240 && c[2] > 240), "{n}");
    }

    public_apply(&env);
    // Смена стиля поверх и новый ярлык; оригиналы при этом не теряются.
    let i = apply(&env, Some(cfg("bw"))).unwrap();
    assert_eq!((i.done, i.public_done), (5, 1));
    let fresh = desk.join("Новый.lnk");
    make_lnk(&fresh, "C:\\Windows\\explorer.exe", "");
    let fresh_was = std::fs::read(&fresh).unwrap();
    sync(&env);
    assert_eq!(info(&env).done, 6);
    // Пользователь сам сменил значок — при возврате его выбор остаётся.
    let mine = desk.join("Мой.lnk");
    make_lnk(&mine, "C:\\Windows\\System32\\cmd.exe", "");
    sync(&env);
    set_link(Kind::Lnk, &mine.to_string_lossy(), "C:\\Windows\\System32\\shell32.dll", 4).unwrap();

    public_restore(&env, env.dir.clone());
    assert!(looks(&common) == common_was, "общий ярлык выглядит как раньше");
    let i = restore(&env, false).unwrap();
    assert!(i.failed.is_empty() && !i.on && i.done == 0, "{:?} {}", i.failed, i.done);
    for (p, b) in files.iter().zip(&before).take(3) {
        assert_eq!(&std::fs::read(p).unwrap(), b, "{p:?}");
    }
    assert_eq!(std::fs::read(&fresh).unwrap(), fresh_was);
    assert_eq!(get_loc(&env, Kind::Lnk, &mine.to_string_lossy()).unwrap(), ("C:\\Windows\\System32\\shell32.dll".into(), 4));
    assert!(!desk.join("Папка").join("desktop.ini").exists());
    assert_eq!(attrs(&desk.join("Папка")).unwrap() & READONLY, 0);
    assert_eq!(attrs(&own).unwrap() & (HIDDEN | SYSTEM), HIDDEN | SYSTEM);
    assert_eq!(reg_get(&bin, "full"), Some((BIN_FULL.into(), REG_EXPAND_SZ.0)));
    assert!(!env.ours(&reg_get(&bin, "").unwrap().0));

    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide(&clsid).as_ptr()));
    }
    set_attrs(&own, 0);
    set_attrs(&desk.join("Своя"), 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// Только для сборщика: меняет настоящий рабочий стол. ICON_STEP = стиль или «restore».
#[test]
#[ignore]
fn real_desktop() {
    let env = Env::real();
    let step = std::env::var("ICON_STEP").unwrap();
    let i = if step == "restore" {
        public_restore(&env, env.dir.clone());
        restore(&env, false).unwrap()
    } else {
        let i = apply(&env, Some(Cfg { tint: if step == "neon" { 1.0 } else { 0.0 }, hue: 195.0, ..cfg(&step) })).unwrap();
        public_apply(&env);
        i
    };
    println!("{}", serde_json::to_string(&i).unwrap());
    assert!(i.failed.is_empty(), "{:?}", i.failed);
}
