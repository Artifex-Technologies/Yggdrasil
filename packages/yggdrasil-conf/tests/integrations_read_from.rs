//! `integrations::read_from`, in a program of its own: what it says holds for the whole program.

use yggdrasil_conf::integrations;

#[test]
fn a_program_reads_its_integrations_from_the_folders_it_names() {
    let folder = std::env::temp_dir().join(format!("yggdrasil-conf-read-from-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("monitor.conf"), "kind = security\nname = Example Monitor\n").unwrap();
    integrations::read_from(vec![folder.clone()]);
    let ids: Vec<String> = integrations::all().iter().map(|i| i.id()).collect();
    assert_eq!(ids, ["monitor"], "and nothing of this computer's");
    assert_eq!(integrations::security().and_then(|i| i.get("name")), Some("Example Monitor"));
    std::fs::remove_dir_all(&folder).unwrap();
}
