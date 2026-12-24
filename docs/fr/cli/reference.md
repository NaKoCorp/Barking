---
title: Référence
description: Chaque commande et chaque option de barking, les variables d'environnement, le contenu du répertoire de données et les codes de sortie.
---

Cette page liste chaque commande de `barking`, avec son synopsis et ses options. Les pages de guide expliquent quand et pourquoi s'en servir. `barking <commande> --help` affiche les mêmes synopsis.

Dans les synopsis, `<CONTACT>` désigne l'alias ou l'empreinte d'un contact (avec ou sans tirets), et `<FINGERPRINT>` l'empreinte d'une demande de contact, avec ou sans tirets, en majuscules ou en minuscules.

## Options globales

### barking

```text
barking [--home <DIR>] <COMMAND>
```

| Option | Description |
|---|---|
| `--home <DIR>` | Répertoire de données. Par défaut : `~/.barking`. Accepté avant ou après le nom de la commande. |
| `-h`, `--help` | Affiche l'aide, de `barking` ou d'une commande. |

Le binaire n'a pas d'option `--version`.

## Identité

### barking init

```text
barking init --name <DEVICE>
```

Crée une nouvelle identité dans le répertoire de données et affiche son empreinte et sa phrase de récupération de 24 mots. Demande la phrase de passe deux fois. Refuse si le répertoire contient déjà une identité. Voir [Identité](identity.md#créer-une-identité).

| Option | Description |
|---|---|
| `--name <DEVICE>` | Nom de cet appareil, inscrit dans son certificat. Obligatoire. |

### barking recover

```text
barking recover --name <DEVICE>
```

Restaure une identité à partir de sa phrase de récupération, lue sur l'entrée standard, dans un répertoire de données sans identité. Demande une nouvelle phrase de passe deux fois. Ni les contacts ni les messages ne sont restaurés. Voir [Identité](identity.md#restaurer-une-identité).

| Option | Description |
|---|---|
| `--name <DEVICE>` | Nom de cet appareil. Obligatoire. |

### barking whoami

```text
barking whoami
```

Affiche l'empreinte de l'identité.

### barking card

```text
barking card --display-name <NAME>
```

Affiche votre carte de contact (`barking3:…`) et enregistre le nom affiché, que porteront vos prochaines invitations. Voir [Identité](identity.md#afficher-votre-carte-de-contact).

| Option | Description |
|---|---|
| `--display-name <NAME>` | Le nom que voient vos contacts. Obligatoire. |

## Contacts

### barking add

```text
barking add <CARD> [--alias <ALIAS>] (--out <DIR> | --no-invite)
```

Ajoute un contact à partir de sa carte et écrit les paquets d'invitation. Voir [Contacts](contacts.md#ajouter-un-contact).

| Option | Description |
|---|---|
| `<CARD>` | La carte de contact, sous forme de texte. |
| `--alias <ALIAS>` | Nom local du contact, 64 octets au plus. |
| `--out <DIR>` | Dossier des paquets d'invitation (créé s'il manque). Obligatoire, sauf avec `--no-invite`. |
| `--no-invite` | Ajoute le contact sans envoyer d'invitation. |

### barking invite

```text
barking invite <CONTACT> --out <DIR>
```

Renvoie l'invitation, au plus une fois par jour. Voir [Contacts](contacts.md#inviter-à-nouveau).

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets d'invitation. Obligatoire. |

### barking requests

```text
barking requests
```

Liste les demandes de contact en attente : empreinte, nom déclaré, code de sécurité, invitations et messages retenus, dernier paquet. Voir [Contacts](contacts.md#répondre-aux-demandes-de-contact).

### barking accept

```text
barking accept <FINGERPRINT> --out <DIR> [--alias <ALIAS>]
```

Accepte une demande de contact : ajoute le contact, affiche les messages retenus et écrit les paquets de réponse.

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets de réponse. Obligatoire. |
| `--alias <ALIAS>` | Nom local du nouveau contact. |

### barking refuse

```text
barking refuse <FINGERPRINT> [--out <DIR>]
```

Refuse une demande de contact. Rien n'est envoyé à son auteur.

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets qui informent vos autres appareils. Sans lui, ils attendent dans la file d'envoi. |

### barking block

```text
barking block <FINGERPRINT> [--out <DIR>]
```

Bloque l'auteur d'une demande de contact : ses invitations suivantes sont écartées.

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets qui informent vos autres appareils. Sans lui, ils attendent dans la file d'envoi. |

### barking remove

```text
barking remove <CONTACT>
```

Retire un contact, ses sessions et ses paquets en file. L'historique des messages est conservé.

### barking contacts

```text
barking contacts
```

Liste les contacts : alias, empreinte, `verified` ou `unverified`, état de votre invitation (`-`, `invited`, `unanswered`, `accepted`). Voir [Contacts](contacts.md#lister-vos-contacts).

### barking alias

```text
barking alias <CONTACT> <ALIAS>
```

Change l'alias d'un contact. Un alias vide le supprime ; au-delà de 64 octets, il est refusé.

### barking safety

```text
barking safety <CONTACT> [--verified]
```

Affiche le code de sécurité partagé avec un contact : 12 groupes de 5 chiffres. Voir [Contacts](contacts.md#code-de-sécurité).

| Option | Description |
|---|---|
| `--verified` | Marque le contact comme vérifié. |

## Messages

### barking send

```text
barking send <CONTACT> <TEXT> --out <DIR>
```

Chiffre un texte (4 000 octets d'UTF-8 au plus) et écrit un fichier `.pkt` par paquet. Les paquets attendent aussi dans la file d'envoi. Voir [Messages](messages.md#envoyer-un-message).

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets (créé s'il manque). Obligatoire. |

### barking receive

```text
barking receive <FILES>... [--out <DIR>]
```

Traite des fichiers de paquets et affiche une ligne par paquet. Voir [Messages](messages.md#recevoir-des-paquets-depuis-des-fichiers).

| Option | Description |
|---|---|
| `<FILES>...` | Un ou plusieurs fichiers `.pkt`. |
| `--out <DIR>` | Dossier des accusés de réception des messages reçus. Sans lui, les accusés ne sont pas écrits (ils attendent tout de même dans la file d'envoi). |

### barking messages

```text
barking messages <CONTACT>
```

Affiche les messages échangés avec un contact, un par ligne : date (UTC), sens, état, texte. Voir [Messages](messages.md#lire-une-conversation).

### barking outbox

```text
barking outbox --out <DIR>
```

Écrit chaque paquet encore présent dans la file d'envoi (en attente de son accusé ou d'un envoi), puis leur nombre. Voir [Messages](messages.md#réécrire-les-paquets-en-attente).

| Option | Description |
|---|---|
| `--out <DIR>` | Dossier des paquets (créé s'il manque). Obligatoire. |

### barking sync

```text
barking sync [--no-web-list]
```

Renouvelle les clés de cet appareil quand c'est dû (tous les 7 jours) et détruit les anciennes, puis dépose les paquets en attente sur les relais, récupère vos boîtes aux lettres, traite ce qui a été reçu, et met en file les mises à jour de clés dues à vos contacts et appareils. 3 minutes au plus. Si aucun relais ne répond, essaie les relais des listes de relais signées pendant 20 secondes au plus, puis synchronise une fois de plus si l'un d'eux a répondu. Voir [Messages](messages.md#synchroniser-avec-les-relais).

| Option | Description |
|---|---|
| `--no-web-list` | Pour cette fois, ne télécharge pas la liste signée depuis son site web quand aucun relais ne répond. Une liste déjà reçue sert toujours. |

L'hébergeur du site, GitHub, voit votre adresse IP quand la liste est téléchargée : seulement quand aucun relais ne répond, au plus toutes les 6 heures après une liste valide et toutes les 15 minutes après un échec. Cette version ne fait encore confiance à aucun signataire : elle saute cette étape et ne contacte aucun site. Voir [Sécurité](../security/index.md#la-liste-de-relais-signée).

### barking log

```text
barking log [--limit <N>]
```

Affiche le journal de transparence de cet appareil, les plus anciennes des entrées retenues en premier.

| Option | Description |
|---|---|
| `--limit <N>` | Nombre d'entrées les plus récentes à afficher. Par défaut : `50`. |

## Appareils

Les quatre étapes d'une liaison sont décrites dans [Appareils](devices.md#lier-un-appareil).

### barking link offer

```text
barking link offer --out <FILE>
```

Sur l'appareil administrateur : écrit une offre de liaison, valable 10 minutes et utilisable une seule fois.

| Option | Description |
|---|---|
| `--out <FILE>` | Fichier de l'offre (écrit avec les droits `0600`). Obligatoire. |

### barking link request

```text
barking link request --offer <FILE> --name <DEVICE> --out <FILE>
```

Sur le nouvel appareil : crée le répertoire de données et écrit la demande de liaison. Demande une nouvelle phrase de passe deux fois.

| Option | Description |
|---|---|
| `--offer <FILE>` | L'offre écrite par `link offer`. Obligatoire. |
| `--name <DEVICE>` | Nom du nouvel appareil. Obligatoire. |
| `--out <FILE>` | Fichier de la demande. Obligatoire. |

### barking link accept

```text
barking link accept --request <FILE> --out <FILE> [--history <FILE>] [--packets <DIR>]
```

Sur l'appareil administrateur : accepte la demande, signe la nouvelle liste d'appareils et écrit le lot de liaison.

| Option | Description |
|---|---|
| `--request <FILE>` | La demande écrite par `link request`. Obligatoire. |
| `--out <FILE>` | Fichier du lot de liaison. Obligatoire. |
| `--history <FILE>` | Écrit en plus l'historique chiffré des messages dans ce fichier (distinct de `--out`). |
| `--packets <DIR>` | Dossier des paquets destinés à vos contacts et à vos appareils. Sans lui, ils attendent dans la file d'envoi (`barking outbox`). |

### barking link finish

```text
barking link finish --bundle <FILE> [--history <FILE>]
```

Sur le nouvel appareil : finalise la liaison avec le lot, et importe l'historique s'il est fourni.

| Option | Description |
|---|---|
| `--bundle <FILE>` | Le lot de liaison écrit par `link accept`. Obligatoire. |
| `--history <FILE>` | L'historique écrit par `link accept --history`. |

## Nœuds relais

Voir [Nœuds relais](nodes.md) pour la façon dont le client trouve les relais.

### barking node add

```text
barking node add <ADDRESS> <ID>
```

Ajoute un nœud à la main. `<ADDRESS>` est de la forme `IP:port` ; `<ID>` est l'identifiant de 52 caractères en base32 publié par son opérateur. Le nœud doit répondre et prouver son identité avant d'être ajouté.

### barking node list

```text
barking node list
```

Liste les nœuds connus : identifiant court, `confirmed` ou `candidate`, score, `avoided`, et l'adresse des nœuds ajoutés à la main.

### barking node remove

```text
barking node remove <ID>
```

Retire un nœud ajouté à la main. Un nœud connu aussi par le réseau reste connu.

## Recensement du réseau

### barking census

```text
barking census [--out <FILE>] [--deadline <SECS>] [--ipdb <FILE>]
```

Parcourt le réseau à partir des nœuds de `BARKING_SEEDS` et écrit en JSON, sans adresses, les nœuds qui ont répondu. N'a besoin d'aucune identité. Voir [Recensement du réseau](census.md).

| Option | Description |
|---|---|
| `--out <FILE>` | Fichier de sortie. Par défaut : la sortie standard. |
| `--deadline <SECS>` | Durée maximale de l'ensemble, en secondes. Par défaut : `600`. |
| `--ipdb <FILE>` | Base d'adresses IP (`ipdb.bin`) pour situer chaque nœud d'après l'adresse sur laquelle il a répondu. |

## Clés de modération

Ces commandes créent les clés dont NakoCorp se sert pour la modération. Elles n'ont besoin d'aucune identité, et une personne qui utilise Barking n'a jamais à les lancer.

### barking keys new

```text
barking keys new <moderation|bulletin|reserve|relay-list> --out <FICHIER>
```

Crée une paire de clés, écrit sa moitié privée dans `<FICHIER>` (une ligne, permissions `0600`) et affiche sa moitié publique. Un fichier existant n'est jamais écrasé : `<FICHIER> already exists`.

| Type | Clé | Moitié publique |
|---|---|---|
| `moderation` | Clé hybride X25519 + ML-KEM-768 pour laquelle les dossiers de signalement sont scellés. | 1 216 octets |
| `bulletin` | Clé Ed25519 qui signe le bulletin de modération à chaque déploiement du site. | 32 octets |
| `reserve` | Clé Ed25519 gardée hors ligne. Elle ne signe qu'un bulletin qui retire la clé de bulletin. | 32 octets |
| `relay-list` | Clé Ed25519 gardée hors ligne qui signe la liste des relais. | 32 octets |

La moitié publique s'affiche sur deux lignes :

```text
keyid=<16 caractères hexadécimaux : les 8 premiers octets du SHA-256 de la clé publique>
public=<la clé publique en hexadécimal>
```

### barking keys public

```text
barking keys public <FICHIER>
```

Réaffiche les deux lignes de `keys new` à partir d'un fichier de clé privée. Tout autre fichier : `Not a moderation, bulletin, reserve or relay list key file`.

### barking bulletin verify

```text
barking bulletin verify <FICHIER|URL> [--key <HEX>]... [--after <SECS>]
```

Vérifie un bulletin de modération, depuis un fichier ou une adresse `https://`, et affiche sa date (`issued_at`), son expiration (`expires_at`), son nombre d'exclusions, les clés qu'il retire et s'il est périmé. Un bulletin refusé affiche la raison : `Bulletin refused: …`.

| Option | Effet |
|---|---|
| `--key <HEX>` | Une clé publique de confiance (64 caractères hexadécimaux, la ligne `public=` de `keys public`), à la place des clés intégrées à Barking. Répétable. |
| `--after <SECS>` | La date du dernier bulletin accepté : un bulletin plus ancien est refusé. |

### barking bulletin sign-reserve

```text
barking bulletin sign-reserve --key <FICHIER> --payload <FICHIER> --out <FICHIER>
```

Signe un bulletin à la main avec la clé de réserve, après la compromission de la clé de bulletin. Le fichier donné à `--payload` contient le JSON à signer ; son `retired_keys` doit nommer au moins une clé, sinon la clé de réserve ne signe pas : `The reserve key only signs a bulletin that retires a key`. Un fichier de sortie existant n'est jamais écrasé.

### barking relay-list sign

```text
barking relay-list sign --key <FICHIER> --relays <TXT> --seq <N> --out <FICHIER> [--days <JOURS>] [--skip-check]
```

Signe la liste des relais avec la clé de liste de relais et écrit le fichier de liste. `<TXT>` contient un `id@ip:port` par ligne ; `#` commence un commentaire. Chaque relais doit d'abord prouver son identité : un relais qui ne répond pas est nommé par sa ligne (`line 2`), jamais par son adresse, et rien n'est écrit. Un fichier de sortie existant n'est jamais écrasé.

| Option | Effet |
|---|---|
| `--seq <N>` | Le numéro de la liste. Les clients refusent une liste numérotée en dessous de la dernière acceptée. |
| `--days <JOURS>` | Validité, de 1 à 90 (90 par défaut). |
| `--skip-check` | Signe sans demander aux relais de répondre. |

### barking relay-list verify

```text
barking relay-list verify <FICHIER|URL> [--key <HEX>]... [--expires-within <JOURS>]
barking relay-list verify --pinned [--expires-within <JOURS>]
```

Vérifie une liste de relais, depuis un fichier ou une adresse `https://`, et affiche son signataire (`signer=`), son numéro (`seq=`), son expiration (`expires_at=`) et son nombre de relais (`relays=`). Une liste refusée affiche la raison : `Relay list refused: …`.

| Option | Effet |
|---|---|
| `--key <HEX>` | Une clé publique de confiance (64 caractères hexadécimaux), à la place des signataires intégrés à Barking. Répétable. |
| `--pinned` | Vérifie la liste à chaque adresse de chaque signataire intégré à Barking, chacune avec la clé de ce signataire. Affiche le nombre de signataires (`signers=`), puis chaque adresse (`url=`), et échoue si une vérification échoue. Sans signataire intégré, comme dans cette version, affiche `signers=0` et réussit. |
| `--expires-within <JOURS>` | Échoue si la liste expire dans ce nombre de jours. |

### barking gate-keys

```text
barking gate-keys <HÔTE:PORT> <ID>
```

Demande à un guichet d'admission ses clés publiques du jour et les affiche en JSON, une entrée par jour (`day`, `n`) : ce que la construction du site écrit dans le champ `admission.keys` du bulletin. `<ID>` est l'identifiant du guichet, tiré de son entrée dans le bulletin. Chaque clé est vérifiée avant d'être affichée. Aucune identité n'est requise. Un guichet qui ne répond pas affiche `Gate not reached: …`.

### barking appeal new

```text
barking appeal new --out <FICHIER>
```

Écrit mon recours contre une exclusion de mon identité : une ligne, datée de maintenant et signée par cet appareil avec la liste d'appareils de mon identité. Il prouve que son auteur contrôle l'identité exclue. Colle-le dans l'e-mail à `support@nakocorp.com`. Un fichier de sortie existant n'est jamais écrasé.

### barking appeal verify

```text
barking appeal verify <FICHIER>
```

Vérifie un recours et affiche l'identité qu'il prouve (`identity=`), son entrée d'exclusion (`entry=`, comme dans le bulletin), sa date (`at=`) et le nom de l'appareil qui l'a signé (`device=`). Ne demande aucune identité. Un recours refusé affiche la raison : `Appeal refused: …`.

## Signalements

Un dossier de signalement contient des messages qu'un contact a envoyés, avec la preuve qu'il les a envoyés. Il est scellé pour la clé de modération de NakoCorp : seule NakoCorp l'ouvre. L'app en construit un quand tu signales un contact ; ces commandes font de même en ligne de commande, et permettent à NakoCorp d'en vérifier un.

### barking report new

```text
barking report new <CONTACT> --key <FICHIER> [--category <MOTIF>] [--request] --out <FICHIER>
```

Écrit un dossier de signalement sur `<CONTACT>` (alias ou empreinte) avec tous ses messages qui peuvent être signalés, les 100 plus récents au plus. Seuls les messages reçus de ce contact, avec leur preuve, peuvent l'être. Une pièce jointe est décrite (type, taille), jamais jointe.

| Option | Effet |
|---|---|
| `--key <FICHIER>` | Les lignes publiques de la clé de modération, telles que `barking keys public` les affiche. |
| `--category <MOTIF>` | `illegal`, `harassment`, `intimate-images`, `spam` ou `other` (par défaut). |
| `--request` | Signale une demande de contact au lieu d'un contact : `<CONTACT>` est l'empreinte du demandeur. Le dossier contient la carte du demandeur et la preuve de son invitation, pas les messages en attente. |
| `--out <FICHIER>` | Le fichier à écrire. Un fichier existant n'est jamais écrasé : `<FICHIER> already exists`. |

### barking report open

```text
barking report open <FICHIER> --key <FICHIER>
```

Ouvre un dossier de signalement avec le fichier privé de la clé de modération (`barking keys new moderation`). N'a besoin d'aucune identité. Affiche le signaleur, l'identité signalée et ses appareils, puis chaque message avec sa date, son appareil et son verdict : `verified`, ou `NOT VERIFIED` avec le motif (appareil inconnu, appareil d'une autre identité, certificat, ou cachet qui ne correspond pas au contenu, à la date, à l'appareil ou au destinataire). Il finit par l'entrée d'exclusion de l'identité signalée, prête pour le bulletin de modération :

```text
Exclusion entry: { "id": "<64 caractères hexadécimaux>", "since": "<date du jour>" }
```

Une autre clé, ou un fichier modifié : `The report does not open with this key (wrong key or altered file)`. Un fichier de plus de 512 Kio : `Report file too large`.

## Variables d'environnement

| Variable | Utilisée par | Effet |
|---|---|---|
| `BARKING_PASSPHRASE` | toute commande qui ouvre ou crée la base | Sert de phrase de passe au lieu de la saisie (confirmation comprise). Une valeur vide est refusée. Elle peut fuiter par l'historique du shell et l'environnement des processus : réservez-la aux tests et aux scripts. |
| `BARKING_SEEDS` | `census` | Nœuds d'amorçage, `<identifiant>@<ip:port>`, séparés par des espaces, des virgules ou des retours à la ligne. |
| `HOME` | toute commande sans `--home` | Situe le répertoire de données par défaut, `$HOME/.barking`. Sans elle : `Home directory not found: use --home`. |
| `BARKING_TEST_ALLOW_PRIVATE` | `sync`, `node`, `census`, en compilation de débogage seulement | À `1`, accepte les relais sur des adresses non routables. Une compilation release ne la lit jamais. Voir [Nœuds relais](nodes.md#tester-avec-un-relais-local). |

## Répertoire de données

`~/.barking` par défaut, ou le dossier indiqué par `--home`. Un répertoire contient une identité.

| Fichier | Contenu |
|---|---|
| `barking.db` | La base SQLCipher, chiffrée avec une clé dérivée de votre phrase de passe : clés, liste d'appareils, contacts, sessions, messages, file d'envoi, état réseau (relais connus, nœuds ajoutés à la main, avancement des récupérations), journal de transparence. |
| `salt` | 16 octets aléatoires, créés par `init`, `recover` ou `link request`, qui servent avec la phrase de passe à dériver la clé de la base (Argon2id, 64 Mio, 3 passes). |

Quand `barking` crée le répertoire, il lui donne les droits `0700`. S'il existe déjà et reste ouvert aux autres utilisateurs, `init`, `recover` et `link request` affichent `Warning: the data directory is accessible to other users: restrict it (chmod 700)`. Les fichiers de liaison (`link offer`, `link request`, `link accept`) sont écrits avec les droits `0600`. Les fichiers de paquets reçoivent vos droits par défaut.

Une base écrite par une version précédente n'est pas migrée : les commandes s'arrêtent avec `Error: database written by an earlier version`. Créez une nouvelle identité dans un autre répertoire, ou restaurez la vôtre depuis sa phrase à cet endroit.

## Codes de sortie

| Code | Signification |
|---|---|
| `0` | Succès. Aussi pour `sync` quand aucun relais n'a pu être joint (`network unreachable, nothing is lost`). |
| `1` | Une erreur, affichée sur une ligne de la sortie d'erreur. Par exemple `Incorrect passphrase`, `Unknown contact: <nom>`, ``No identity in <dossier>: run `barking init` ``, `Text too long`, `no known node: add a contact or a node`. |
| `2` | Ligne de commande invalide : commande ou option inconnue, argument manquant. L'erreur est suivie de la ligne d'usage. |

Messages d'erreur courants :

| Message | Signification |
|---|---|
| `Incorrect passphrase` | La phrase de passe n'ouvre pas la base. |
| ``No identity in <dossier>: run `barking init` `` | Le répertoire de données ne contient pas d'identité (ou pas de fichier de sel). |
| `An identity already exists in <dossier>: nothing was modified` | `init`, `recover` ou `link request` sur un répertoire qui en contient une. |
| `Unknown contact: <nom>` | Aucun contact avec cet alias ou cette empreinte. |
| `No contact request from: <empreinte>` | Aucune demande en attente avec cette empreinte. |
| `This device does not hold the root key` | Une commande de liaison sur un autre appareil que l'appareil administrateur. |
| ``This device is waiting for its link to finish: run `barking link finish` `` | L'appareil se trouve entre `link request` et `link finish`. |
| `Link rejected: <raison>` | Par exemple `offer expired`, `offer missing or already used`, `invalid MAC`. |
| `<dossier>: packets directory unusable (<raison>); nothing was modified` | Le dossier `--out` ne peut être ni créé ni écrit. |
| `I/O error: <raison>` | Un fichier n'a pas pu être lu ou écrit. |
