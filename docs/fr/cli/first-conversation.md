---
title: Votre première conversation
description: Créer deux identités sur une machine, échanger des paquets sous forme de fichiers, puis voir ce qui change quand un relais les transporte.
---

Ce tutoriel déroule une conversation complète sur une seule machine : deux identités, Alice et Bob, dans deux répertoires de données. Les paquets passent de l'une à l'autre sous forme de fichiers, sans aucun relais. La dernière partie montre le même échange à travers un relais, avec `barking sync`.

Toutes les sorties ci-dessous viennent d'une exécution réelle de `barking` 0.15.0 (pour la partie relais, une compilation de débogage reliée à un relais sur la même machine). Les empreintes, les noms de paquets et les dates seront différents chez vous. <!-- x-release-please-version -->

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Préparer un bac à sable

1. **Procurez-vous le binaire.** Installez `barking` depuis une release, ou compilez-le depuis un clone du dépôt (voir [Installer](../start/install.md)) :

   ```sh
   cargo build --release -p barking-cli
   ```

   Le binaire se trouve dans `target/release/barking`. Les commandes qui suivent supposent qu'il est dans votre `PATH`.

2. **Travaillez dans un dossier temporaire.** Les deux identités vivent dans des sous-dossiers, `alice` et `bob`, passés à chaque commande avec `--home` :

   ```sh
   PLAYGROUND="$(mktemp -d)"
   cd "$PLAYGROUND"
   ```

3. **Fixez une phrase de passe pour l'essai.** Chaque commande demande la phrase de passe qui chiffre la base de données. Pour un essai jetable, la variable d'environnement `BARKING_PASSPHRASE` évite de la retaper à chaque fois :

   ```sh
   export BARKING_PASSPHRASE=test-pass
   ```

   Ne faites pas cela pour une vraie identité : une variable d'environnement peut finir dans l'historique du shell et reste visible des autres processus de votre utilisateur. Sans elle, `barking` demande la phrase de passe sans l'afficher.

## Créer les deux identités

1. **Créez Alice.** `--name` nomme cet appareil ; vos contacts ne le voient pas comme votre nom.

   ```sh
   barking --home alice init --name laptop
   ```

   ```text
   Identity created.
   Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q

   Recovery phrase (24 words):
   <24 words, shown only once>

   Write it down offline: it alone lets you recover your identity.
   ```

   La phrase de récupération ne s'affiche qu'ici. Notez-la hors ligne ; elle n'est pas reproduite sur cette page.

2. **Créez Bob.**

   ```sh
   barking --home bob init --name desktop
   ```

   ```text
   Identity created.
   Fingerprint: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
   ...
   ```

3. **Écrivez chaque carte de contact dans un fichier.** `--display-name` est le nom que vos contacts voient dans votre carte et dans vos invitations. Lancez `card` une fois avant d'ajouter des contacts, pour que vos invitations le portent.

   ```sh
   barking --home alice card --display-name Alice > alice.card
   barking --home bob card --display-name Bob > bob.card
   ```

   Une carte tient sur une ligne de texte qui commence par `barking3:`. Elle ne contient aucune clé privée.

## Alice écrit à Bob

1. **Alice ajoute Bob à partir de sa carte.** Les paquets d'invitation, trois par appareil de Bob, sont écrits dans le dossier `to-bob`.

   ```sh
   barking --home alice add "$(cat bob.card)" --alias bob --out to-bob
   ```

   ```text
   Contact added: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
   to-bob/50f7cb0160052f68d401dbbed5150fcd.pkt
   to-bob/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt
   to-bob/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt
   ```

   L'alias `bob` est un nom local : Alice peut désormais taper `bob` partout où une commande attend un contact.

2. **Alice écrit un premier message.** Il peut partir avant que Bob réponde : le client de Bob le garde avec l'invitation.

   ```sh
   barking --home alice send bob "Hello Bob, this is Alice." --out to-bob
   ```

   ```text
   to-bob/4adda6a1f31d200f384fdafcc422711e.pkt
   ```

## Bob accepte

1. **Bob lit les paquets.** Dans la vraie vie, Alice lui remettrait le dossier `to-bob` sur une clé USB ou joindrait les fichiers à un e-mail.

   ```sh
   barking --home bob receive to-bob/*.pkt --out to-alice
   ```

   ```text
   to-bob/50f7cb0160052f68d401dbbed5150fcd.pkt: quarantined: contact request awaiting its card
   to-bob/4adda6a1f31d200f384fdafcc422711e.pkt: quarantined: unknown sender
   to-bob/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt: nothing to show
   to-bob/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt: Contact request from 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q (Alice)
   ```

   Une invitation se compose de trois paquets de même taille : le premier annonce la carte d'Alice, le deuxième la porte, le troisième sert de remplissage, pour que leur forme ne révèle rien. Le premier est gardé jusqu'à l'arrivée de la carte. Le message est arrivé avant que Bob connaisse Alice : il est mis de côté, pas perdu. Une fois la carte lue, la demande apparaît et le message y est rattaché (quand le message arrive après la carte, la ligne indique `quarantined: pending contact request`).

2. **Bob consulte ses demandes.**

   ```sh
   barking --home bob requests
   ```

   ```text
   75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q  Alice  code 18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763  1 invitations  1 messages pending  last 2026-12-04 00:09:49
   ```

   La ligne donne l'empreinte, le nom qu'Alice s'est choisi, le code de sécurité et ce qui attend. Le nom n'est qu'une déclaration : c'est le code de sécurité qui prouve qui a envoyé la demande (voir la dernière étape).

3. **Bob accepte la demande.** Les paquets de réponse vont dans `to-alice`, et le message retenu s'affiche.

   ```sh
   barking --home bob accept 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q --alias alice --out to-alice
   ```

   ```text
   Contact added: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   [alice] Hello Bob, this is Alice.
   replayed: nothing to show
   to-alice/3ca54ea3486a746ca8cd096ff1d24119.pkt
   Receipts of the replayed messages, if any, go out with `barking outbox`
   ```

   `replayed: nothing to show` correspond à l'invitation elle-même, rejouée sans rien à afficher. L'accusé de réception du message d'Alice n'est pas écrit ici : il attend dans la file d'envoi de Bob.

4. **Alice lit la réponse de Bob.**

   ```sh
   barking --home alice receive to-alice/*.pkt --out to-bob2
   barking --home alice contacts
   ```

   ```text
   to-alice/3ca54ea3486a746ca8cd096ff1d24119.pkt: nothing to show
   bob  2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba  unverified  accepted
   ```

   La réponse ne contient pas de texte, mais elle ouvre la session : Bob passe à `accepted` dans les contacts d'Alice.

## Un message et son accusé de réception

1. **Bob répond.**

   ```sh
   barking --home bob send alice "Hi Alice, got it." --out to-alice2
   ```

2. **Alice le reçoit et écrit l'accusé de réception.**

   ```sh
   barking --home alice receive to-alice2/*.pkt --out to-bob2
   ```

   ```text
   [bob] Hi Alice, got it.
     receipt: to-bob2/13ae6a8db90fb759c1c3346966e21b3d.pkt
   ```

   Un dossier neuf pour chaque lot garde la sortie courte : un paquet lu une deuxième fois est signalé `duplicate` et ne change rien.

3. **Bob lit l'accusé de réception.**

   ```sh
   barking --home bob receive to-bob2/*.pkt
   barking --home bob messages alice
   ```

   ```text
   to-bob2/13ae6a8db90fb759c1c3346966e21b3d.pkt: delivered ✓
   2026-12-04 00:09:50  ←  received  Hello Bob, this is Alice.
   2026-12-04 00:09:58  →  delivered  Hi Alice, got it.
   ```

## Comparer le code de sécurité

Chaque côté calcule le même code à partir des deux empreintes :

```sh
barking --home alice safety bob
barking --home bob safety alice --verified
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
Contact marked as verified.
```

Avec un vrai contact, comparez le code en personne ou par un canal de confiance avant de le marquer comme vérifié. Voir [Contacts](contacts.md#code-de-sécurité).

## Le même échange à travers un relais

Les fichiers sont un premier transport. L'autre, c'est un nœud relais : `barking sync` dépose ce qui attend dans la file d'envoi et récupère ce qui attend dans vos boîtes aux lettres.

1. **Ajoutez un relais.** Le binaire ne contient pas encore de liste de relais publics : le client ne connaît un relais que par la carte d'un contact ou parce que vous l'ajoutez. Son opérateur publie une adresse et un identifiant :

   ```sh
   barking --home alice node add 203.0.113.7:4433 <identifiant>
   ```

   Le client se connecte, vérifie que le nœud prouve cet identifiant, et répond `Node <8 premiers caractères> added`. Voir [Nœuds relais](nodes.md).

2. **Synchronisez de chaque côté.** Alice synchronise pour déposer ses paquets, Bob pour les récupérer :

   ```sh
   barking --home alice sync
   barking --home bob sync
   ```

   Côté Bob, après qu'Alice l'a invité et lui a écrit un message, la sortie ressemble à ceci (obtenue avec une compilation de débogage et un relais de test sur la même machine, comme décrit dans [Nœuds relais](nodes.md#tester-avec-un-relais-local) ; avec des relais publics, les chiffres diffèrent) :

   ```text
   network: quarantined: contact request awaiting its card
   network: Contact request from ll6a-tzbe-6zev-xqvw-wnoj-g4hc-dhdk-rpmo-gkqb-g5fg-k2ad-xjml-ccnq (Alice)
   network: nothing to show
   network: quarantined: pending contact request
   Poll recorded
   polled 20 mailboxes, received 4 items, deposited 0 (first copies 0, extra 0), avoided 0 nodes, view 1 nodes
   ```

   Bob accepte ensuite comme plus haut (`accept` exige toujours `--out`, et la réponse reste aussi dans la file d'envoi), et les synchronisations suivantes transportent la réponse, les messages et les accusés de réception. Un message reçu pendant une synchronisation indique que son accusé est mis en file :

   ```text
   [bob] Got it, thanks.
     receipt queued for sending
   ```

   L'accusé part à la synchronisation suivante. Le sens de chaque ligne du résumé est expliqué dans [Messages](messages.md#synchroniser-avec-les-relais).

> [!NOTE]
> Une compilation release de `barking` refuse les relais sur des adresses privées ou de bouclage (`127.0.0.1`, `192.168.x.x`, etc.) : un relais d'usage réel a besoin d'une adresse publique. Pour faire tourner le vôtre, voir [Un relais avec Docker](../server/docker.md) ou [systemd](../server/systemd.md). Les essais avec un relais sur votre propre machine sont décrits dans [Nœuds relais](nodes.md#tester-avec-un-relais-local).

## Faire le ménage

Le bac à sable ne contient que des identités de test. Supprimez le dossier temporaire quand vous avez fini :

```sh
cd ~ && rm -rf "$PLAYGROUND"
```

## Pour la suite

- [Identité](identity.md), pour créer votre vraie identité et mettre sa phrase de récupération à l'abri.
- [Contacts](contacts.md) et [Messages](messages.md), pour toutes les options des commandes vues ici.
- [Paquets à la main](by-hand.md), pour utiliser les fichiers comme transport au quotidien.
