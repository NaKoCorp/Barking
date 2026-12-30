---
title: Messages
description: Envoyer et recevoir des messages, suivre leur distribution, synchroniser avec les relais et lire le journal de transparence en ligne de commande.
---

Un message est scellé dans des paquets dès que vous l'écrivez. Ces paquets voyagent ensuite par le chemin de votre choix : sous forme de fichiers que vous transportez, ou par les relais avec `barking sync`. Cette page couvre les deux, et explique comment suivre un message jusqu'au retour de son accusé de réception.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Un relais qui détient la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Voir [Limites](../start/limits.md).

## Envoyer un message

```sh
barking send bob "Hello Bob, this is Alice." --out outgoing
```

```text
outgoing/4adda6a1f31d200f384fdafcc422711e.pkt
```

`send` chiffre le texte pour chacun des appareils du contact, ainsi que pour vos autres appareils, afin qu'ils voient ce que vous avez envoyé. La commande écrit un fichier `.pkt` par paquet dans `--out`, qui est obligatoire. Ces mêmes paquets attendent dans la file d'envoi pour `barking sync`.

- **Taille.** Un texte fait au plus 4 000 octets d'UTF-8. Au-delà, la commande s'arrête avec `Text too long`. Les paquets existent en trois tailles fixes (245 octets, 1 Kio, 16 Kio) : un relais apprend laquelle a servi, pas la longueur du texte.
- **Avant l'acceptation.** Si le contact n'a pas encore accepté votre invitation, le message est retenu chez lui avec la demande, et s'affiche quand il accepte. Le client du contact retient au plus 4 paquets par demande : attendez sa réponse avant d'en écrire davantage.
- **Durée de vie.** Un paquet expire 7 jours après avoir été scellé. Les relais le suppriment alors.

## Recevoir des paquets depuis des fichiers

```sh
barking receive incoming/*.pkt --out receipts
```

`receive` traite chaque fichier et affiche une ligne par paquet. Un message s'affiche avec son expéditeur, et son accusé de réception est écrit dans `--out` :

```text
[bob] Hi Alice, got it.
  receipt: receipts/13ae6a8db90fb759c1c3346966e21b3d.pkt
```

Sans `--out`, la ligne indique `receipt not written (no --out)`. L'accusé attend tout de même dans la file d'envoi : `barking sync` ou `barking outbox` l'enverra plus tard. Dans un message de plusieurs lignes, les lignes qui suivent la première commencent par `  │ `, pour qu'un message ne puisse pas imiter la ligne d'un autre expéditeur. Les caractères de contrôle sont remplacés : un message ne peut pas piloter votre terminal.

Les autres lignes commencent par le nom du fichier :

| Ligne | Signification |
|---|---|
| `delivered ✓` | Un accusé de réception pour l'un de vos messages. |
| `Contact request from <empreinte> (<nom>)` | Une invitation de quelqu'un qui n'est pas un contact. Voir [Contacts](contacts.md#répondre-aux-demandes-de-contact). |
| `duplicate` | Déjà reçu : la copie est ignorée. Plusieurs copies d'un paquet peuvent circuler ; c'est normal. |
| `not for you` | Un paquet que cet appareil ne peut pas ouvrir ou qui ne lui est pas adressé, par exemple un accusé de réception destiné à un autre appareil. |
| `expired` | Sa durée de vie est dépassée. |
| `quarantined: <raison>` | Mis de côté. Par exemple `pending contact request` : le message est retenu avec une demande jusqu'à votre réponse. |
| `synced from one of your devices (<nature>)` | Une mise à jour venue de vos propres appareils : message envoyé, contact, liste d'appareils, etc. |
| `<contact> updated their device list` | Un contact a lié ou retiré un appareil. |
| `nothing to show` | Traité, rien à afficher (par exemple la réponse à votre invitation). |
| `partial frame` | Une partie d'un contenu plus grand ; la suite arrive dans d'autres paquets. |
| `this device was removed from your account` | Un autre de vos appareils a retiré celui-ci. |

Si un fichier est illisible, `receive` le signale, continue avec les autres, puis se termine avec le code 1 (`Some files could not be read`).

## Lire une conversation

```sh
barking messages bob
```

```text
2026-12-04 00:09:49  →  delivered  Hello Bob, this is Alice.
2026-12-04 00:09:58  ←  received  Hi Alice, got it.
```

Une ligne par message : la date (UTC), le sens (`→` envoyé, `←` reçu), l'état et le texte, sur une seule ligne. Les états d'un message envoyé sont :

| État | Signification |
|---|---|
| `pending` | Dans la file d'envoi : aucun relais ne l'a encore accepté (ou il n'est parti que sous forme de fichiers). |
| `sent` | Au moins un relais l'a accepté, pas encore d'accusé de réception. |
| `delivered` | Un accusé de réception est revenu d'au moins un appareil du contact. |
| `rescued` | Pas d'accusé de réception, et une copie de secours a été préparée pour le contact (après 48 heures sans accusé). |
| `failed` | Expiré sans accusé de réception : aucun relais ne l'a jamais accepté, ou les relais qui le détenaient ont confirmé qu'il a expiré sans accusé. Quand ces relais ne peuvent pas tous être interrogés dans la journée qui suit l'expiration, le message reste `sent`. |

## Synchroniser avec les relais

```sh
barking sync
```

<!-- figure: sync-cycle -->

Une synchronisation récupère les paquets qui attendent dans les boîtes aux lettres de vos conversations, dépose la file d'envoi sur les relais responsables de chaque boîte (les accusés de réception d'abord), récupère vos boîtes d'introduction (où arrivent les premiers messages), puis dépose les accusés de ce qui vient d'arriver. Les paquets reçus sont traités au fil de l'eau. Les récupérations reprennent là où elles s'étaient arrêtées et l'avancement est enregistré après chaque réponse : une connexion coupée ne fait pas tout recommencer. Une synchronisation dure 3 minutes au plus.

Une synchronisation entretient aussi les clés de cet appareil, comme l'app iPhone au premier plan : tous les 7 jours, elle renouvelle la pré-clé signée et la clé ML-KEM avec lesquelles vos contacts ouvrent une session, détruit celles retirées depuis plus de 30 jours, et met en file les nouvelles clés pour vos contacts et vos autres appareils, chacune après un délai aléatoire de 72 heures au plus. Synchronisez régulièrement : les nouveaux contacts refusent une carte dont les clés ont plus de 37 jours. Un échec à cette étape affiche `Key maintenance failed: <raison>` et n'arrête pas la synchronisation.

Pour récupérer, le client demande chaque boîte aux lettres où quelque chose peut encore vous attendre : chaque boîte quotidienne de chaque conversation, de 8 jours en arrière jusqu'au lendemain (10 jours), vos boîtes d'introduction, et les boîtes où peut arriver un accusé de réception de vos messages. Les relais responsables de ces boîtes voient ces demandes venir de votre adresse IP.

Déposer un message coûte une petite preuve de travail, qui empêche d'inonder les relais ; les accusés de réception n'en demandent pas. Quand le budget d'une synchronisation est épuisé, les messages restants attendent la suivante.

Une synchronisation entre deux identités de test, côté réception :

```text
[bob] Got it, thanks.
  receipt queued for sending
network: not for you
network: not for you
network: not for you
network: delivered ✓
Poll recorded
polled 31 mailboxes, received 5 items, deposited 1 (first copies 0, extra 0), avoided 0 nodes, view 1 nodes
```

Ce que disent les lignes :

- **Les paquets reçus.** Les mêmes lignes qu'avec `receive`, préfixées par `network`. L'accusé d'un message reçu est `queued for sending`, mis en file pour l'envoi.
- **`Poll recorded`.** Toutes les boîtes ont été récupérées en entier. Sinon : `Poll not recorded: some mailboxes were not fetched in full`, et la synchronisation suivante les récupère à nouveau.
- **Le résumé.** Boîtes récupérées en entier, éléments reçus, paquets déposés (entre parenthèses, les premières copies de messages et les copies supplémentaires ou renvois ; le reste, ce sont des accusés de réception), relais évités, et taille de la vue (les relais que le client connaît).
- **`Node <identifiant> avoided: it lost messages or kept failing`.** Le client cesse d'utiliser un relais qui a perdu des paquets ou échoue sans cesse, et en essaie d'autres.
- **`introductions: partial poll, the rest at the next sync`**, **`proof-of-work budget exhausted: remaining messages at the next sync`**, **`<n> item(s) not processed: fetched again at the next sync`**. Du travail remis à plus tard ; rien n'est perdu.
- **`admission: …`.** Quand le bulletin liste un guichet d'admission, ce qu'a donné la demande de jetons de cette synchronisation : `tokens issued for day <n>` (jetons délivrés) ; `the gate refused (<raison>): no request before tomorrow (UTC)` (refus du guichet, avec par exemple `Excluded`, `Quota` ou `Busy`) ; `the gate was not reached, tried again at the next sync` (guichet injoignable) ; `the gate's answer did not verify` (réponse invalide) ; ou `no node relayed the request` (aucun relais). Pas de ligne quand aucune demande n'était due. Voir [Admission](../server/admission.md).
- **`relay lists: …`.** Aucun relais n'a répondu, et le client a essayé ceux de la [liste de relais signée](../security/index.md#la-liste-de-relais-signée) : `<n> relay(s) answered, syncing again` (des relais ont répondu, nouvelle synchronisation), ou la raison pour laquelle aucun ne l'a fait. Cette version ne fait encore confiance à aucun signataire et n'affiche jamais cette ligne.
- **`network unreachable, nothing is lost`.** Aucun relais n'a répondu (votre connexion est coupée, par exemple). Tout reste en file jusqu'à son expiration ; la commande se termine avec le code 0.

`sync` échoue avec le code 1 quand il ne connaît aucun relais (`no known node: add a contact or a node`), ou quand la synchronisation elle-même échoue (`Sync failed: <raison>`). Pour donner des relais au client, voir [Nœuds relais](nodes.md).

## Réécrire les paquets en attente

```sh
barking outbox --out resend
```

```text
resend/50f7cb0160052f68d401dbbed5150fcd.pkt
resend/c77f43e5280cb86a2dea8d6d5611c777.pkt
resend/401614eca6f195b7d66c3c80edece045.pkt
resend/13ae6a8db90fb759c1c3346966e21b3d.pkt
4 packets pending
```

`outbox` écrit dans `--out` chaque paquet qui attend encore son accusé de réception (ou qui reste à envoyer, comme un accusé). Un paquet reste dans la file jusqu'au retour de son accusé ou jusqu'à son expiration. Servez-vous-en pour renvoyer à la main ce qui n'est peut-être pas arrivé, ou pour écrire les paquets que `accept`, `refuse`, `block` ou `link accept` ont laissés dans la file. Voir [Paquets à la main](by-hand.md).

## Le journal de transparence

```sh
barking log --limit 20
```

Le journal note, pour chaque paquet envoyé ou reçu, ce que les intermédiaires ont pu en voir. Par exemple, pour un premier message :

```text
[2026-12-04 00:09:49] Encrypted packet of 16384 bytes (large tier), expires on 2026-12-11 00:00 UTC. First message of a session: the introduction mailbox is computed from the public keys (signing and key agreement) of the recipient device and the day. Relays see: the size, the type (message or acknowledgement), the hop count, a packet identifier, the mailbox, the expiry. They see neither who you are nor the content. But anyone who has the recipient's contact card can tell that this is a first message for that person.
```

`--limit` fixe le nombre d'entrées affichées, les plus récentes en dernier (50 par défaut). Le journal reste sur cet appareil : il n'est jamais envoyé.

## Pour la suite

- [Paquets à la main](by-hand.md), pour les fichiers comme transport.
- [Nœuds relais](nodes.md), pour les relais qu'utilise `sync`.
- [Référence](reference.md#barking-sync) pour toutes les options.
