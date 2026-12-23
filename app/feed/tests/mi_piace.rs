//! I-69: i "mi piace" si contano solo se verificati, una persona una volta, solo per i contenuti chiesti.
//! Con un nodo finto: un contenuto con più di 500 mi piace non falsa il conto degli altri e resta "almeno".
use m4tr1x_feed::{conta_mi_piace, mi_piace, Reazioni};
use m4tr1x_protocol::Rete;
use m4tr1x_transport::prova::relay_finto_condiviso;
use m4tr1x_transport::{BootstrapInfo, Isolation, OnionV3, Stream, Transport, TransportStatus};
use serde_json::Value;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

fn chiave(versione: u32) -> m4tr1x_identity::ChiaveRuolo {
    use m4tr1x_identity::{deriva, seme_da_parole, Ruolo};
    let seme = seme_da_parole(&(["abandon"; 23].join(" ") + " art"), "").unwrap();
    deriva(&seme, Ruolo::Identity, versione).unwrap()
}

fn reazione(k: &m4tr1x_identity::ChiaveRuolo, testo: &str, tags: &[Vec<String>], quando: u64, rete: Rete) -> Value {
    serde_json::to_value(m4tr1x_protocol::firma_evento(7, testo, tags, quando, rete, &k.pubblica_hex(), |d| k.firma_schnorr(d)).unwrap()).unwrap()
}

fn e(id: &str) -> Vec<Vec<String>> {
    vec![vec!["e".into(), id.into()]]
}

#[test]
fn solo_reazioni_valide_una_per_persona() {
    let (a, b, c) = (chiave(1), chiave(2), chiave(3));
    let uno = "1".repeat(64);
    let due = "2".repeat(64);
    let estraneo = "3".repeat(64);
    let mia_vecchia = reazione(&a, "+", &e(&uno), 100, Rete::Prova);
    let mia_nuova = reazione(&a, "+", &e(&uno), 200, Rete::Prova);
    let id_mia_nuova = mia_nuova["id"].as_str().unwrap().to_string();
    let mut falsa = reazione(&c, "+", &e(&uno), 100, Rete::Prova);
    falsa["content"] = "+ ".into(); // firma non più valida
    let grezzi = vec![
        mia_vecchia,
        mia_nuova,
        reazione(&b, "+", &e(&uno), 100, Rete::Prova),
        reazione(&b, "+", &e(&uno), 101, Rete::Prova), // la stessa persona due volte
        reazione(&c, "-", &e(&uno), 100, Rete::Prova), // non è un mi piace
        reazione(&c, "+", &[vec!["e".into(), uno.clone()], vec!["e".into(), due.clone()]], 100, Rete::Prova), // due contenuti
        reazione(&c, "+", &e(&estraneo), 100, Rete::Prova), // contenuto non chiesto
        reazione(&c, "+", &e(&uno), 100, Rete::Principale), // altra rete
        falsa,
        reazione(&c, "+", &e(&due), 100, Rete::Prova),
    ];
    let r = conta_mi_piace(grezzi, Rete::Prova, &[uno.clone(), due.clone()], Some(&a.pubblica_hex()));
    assert_eq!(r[&uno].quante, 2, "contati male: {:?}", r[&uno]);
    assert_eq!(r[&uno].mia.as_deref(), Some(id_mia_nuova.as_str()), "la mia reazione non è la più recente");
    assert_eq!(r[&due].quante, 1);
    assert_eq!(r[&due].mia, None, "la reazione di un altro presa per mia");
    assert!(!r.contains_key(&estraneo), "contato un contenuto non chiesto");
}

/// Un nodo finto che cade dopo `cade_dopo` collegamenti riusciti.
struct Nodo {
    eventi: Arc<Mutex<Vec<Value>>>,
    collegamenti: AtomicU32,
    cade_dopo: u32,
}

impl Transport for Nodo {
    fn bootstrap(&self) -> impl Future<Output = m4tr1x_transport::Result<BootstrapInfo>> + Send {
        async { Ok(BootstrapInfo { millisecondi: 0, implementazione: "finto" }) }
    }
    fn connect_onion(&self, _h: &OnionV3, _p: u16, _i: Isolation) -> impl Future<Output = m4tr1x_transport::Result<Stream>> + Send {
        let eventi = self.eventi.clone();
        let caduto = self.collegamenti.fetch_add(1, Ordering::SeqCst) >= self.cade_dopo;
        async move {
            let (client, server) = tokio::io::duplex(1 << 20);
            if !caduto {
                tokio::spawn(relay_finto_condiviso(server, eventi));
            }
            Ok(Box::pin(client) as Stream)
        }
    }
    fn status(&self) -> TransportStatus {
        TransportStatus::Pronto
    }
    fn shutdown(&self) -> impl Future<Output = ()> + Send {
        async {}
    }
}

/// 4 contenuti: il primo con 510 mi piace recenti, il secondo con 3 vecchi (uno tuo), il terzo con 1, il quarto senza.
fn affollato(cade_dopo: u32) -> (Nodo, Vec<String>, String, String) {
    use m4tr1x_identity::{deriva, seme_da_parole, Ruolo};
    let seme = seme_da_parole(&(["abandon"; 23].join(" ") + " art"), "").unwrap();
    let k = |v: u32| deriva(&seme, Ruolo::Identity, v).unwrap();
    let ids: Vec<String> = ["1", "2", "3", "4"].iter().map(|c| c.repeat(64)).collect();
    let mut eventi: Vec<Value> = (1..=510).map(|v| reazione(&k(v), "+", &e(&ids[0]), 10_000 + u64::from(v), Rete::Prova)).collect();
    eventi.extend((1..=3).map(|v| reazione(&k(v), "+", &e(&ids[1]), 100, Rete::Prova)));
    let mia_reazione = eventi[510]["id"].as_str().unwrap().to_string();
    eventi.push(reazione(&k(9), "+", &e(&ids[2]), 100, Rete::Prova));
    (Nodo { eventi: Arc::new(Mutex::new(eventi)), collegamenti: AtomicU32::new(0), cade_dopo }, ids, k(1).pubblica_hex(), mia_reazione)
}

#[tokio::test]
async fn un_contenuto_molto_apprezzato_non_falsa_il_conto_degli_altri() {
    let (nodo, ids, mia, mia_reazione) = affollato(u32::MAX);
    let r = mi_piace(&nodo, &OnionV3::from_pubkey([9u8; 32]), Rete::Prova, &ids, Some(&mia)).await.unwrap();
    assert_eq!((r[&ids[0]].quante, r[&ids[0]].oltre), (500, true), "oltre 500 si deve dire \"almeno\"");
    assert_eq!(r[&ids[1]], Reazioni { quante: 3, oltre: false, mia: Some(mia_reazione) }, "conto degli altri falsato o ♥ sparito");
    assert_eq!(r[&ids[2]], Reazioni { quante: 1, oltre: false, mia: None });
    assert_eq!(r[&ids[3]], Reazioni::default());
}

#[tokio::test(start_paused = true)]
async fn se_il_nodo_cade_a_meta_i_conti_restano_ma_segnati_almeno() {
    let (nodo, ids, mia, _) = affollato(1);
    let r = mi_piace(&nodo, &OnionV3::from_pubkey([9u8; 32]), Rete::Prova, &ids, Some(&mia)).await.unwrap();
    assert!(ids.iter().all(|i| r[i].oltre), "un conto incompleto mostrato come esatto: {r:?}");
}
