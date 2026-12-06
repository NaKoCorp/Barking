---
title: Contacts
description: Ajouter un contact à partir de sa carte, répondre aux demandes de contact, comparer les codes de sécurité et gérer les alias en ligne de commande.
---

Un contact est une personne dont vous détenez la carte et avec qui vous avez une session, ou êtes en train d'en ouvrir une. Cette page explique comment ajouter quelqu'un, répondre à ceux qui vous ajoutent, et vérifier qu'un contact est bien celui qu'il prétend être.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

Les commandes qui prennent un `<contact>` acceptent son alias ou son empreinte, avec ou sans tirets.

## Ajouter un contact

```sh
barking add "<carte>" --alias bob --out outgoing
```

`add` vérifie la signature de la carte, ajoute le contact et écrit les paquets d'invitation dans `outgoing`, trois fichiers `.pkt` par appareil du contact :

```text
Contact added: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
outgoing/50f7cb0160052f68d401dbbed5150fcd.pkt
outgoing/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt
outgoing/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt
```

L'invitation contient votre carte de contact, chiffrée pour chacun de ses appareils, et le nom affiché que vous avez donné à `barking card`. Pour chaque appareil, elle tient en trois paquets de même taille : un qui annonce la carte, la carte, et un remplissage, pour que leur forme ne révèle rien. Les paquets restent aussi dans la file d'envoi : `barking sync` les dépose également. Transportez les fichiers ou synchronisez, selon ce qui atteint votre contact.

- **`--alias`** donne au contact un nom local. Un alias fait au plus 64 octets, et deux contacts ne peuvent pas partager le même.
- **`--no-invite`** ajoute le contact sans l'inviter (`--out` devient alors inutile). Servez-vous-en quand il vous a déjà invité, ou pour l'inviter plus tard avec `barking invite`.

Une carte mal formée ou mal signée arrête la commande avec `Invalid contact card: <raison>`, et rien n'est ajouté. Une carte d'une version précédente (`barking1:`) donne `Invalid contact card: malformed data: old card format`, et un nom affiché avec des caractères de contrôle, invisibles ou des sauts de ligne donne `malformed data: display name` : demandez une nouvelle carte. Une carte dont les clés ont plus de 37 jours est ajoutée, mais aucune invitation ne part (`Error: contact card too old`) : demandez à votre contact une carte récente. Si le dossier de sortie n'est pas accessible en écriture, rien n'est ajouté non plus.

Vous pouvez écrire à un contact dès que vous l'avez ajouté : son client retient avec l'invitation jusqu'à 4 de vos premiers paquets, en attendant qu'il accepte.

## Inviter à nouveau

```sh
barking invite bob --out outgoing
```

Une invitation se renvoie au plus une fois par jour. Avant ce délai, la commande s'arrête avec `Invitation not sent: possible after <date>` (en UTC). Si tous les appareils du contact ont déjà répondu, elle indique `Invitation: no packet to send (every device already answered)`.

## Répondre aux demandes de contact

Quand quelqu'un vous ajoute, son invitation apparaît comme une demande de contact, pas comme un contact. Rien ne lui est renvoyé tant que vous n'avez pas décidé.

```sh
barking requests
```

```text
75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q  Alice  code 18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763  1 invitations  1 messages pending  last 2026-12-04 00:09:49
```

Chaque ligne donne l'empreinte de l'expéditeur, le nom qu'il s'est choisi (`-` s'il n'en a pas), le code de sécurité, le nombre d'invitations et de messages retenus, et l'heure du dernier paquet. Le nom n'est qu'une déclaration : n'importe qui peut s'appeler Alice. C'est le code de sécurité que vous comparez avec la vraie Alice.

Un client garde au plus 50 demandes en attente ; au-delà, les paquets d'un nouvel expéditeur sont écartés. Une demande qui ne reçoit aucun nouveau paquet pendant 30 jours est supprimée.

Pour chaque demande, trois réponses possibles. Chacune prend l'empreinte telle qu'affichée, avec ou sans tirets, en majuscules ou en minuscules.

1. **Accepter.** Ajoute l'expéditeur à vos contacts, affiche les messages retenus avec la demande et écrit les paquets de réponse dans `--out` (obligatoire) :

   ```sh
   barking accept 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q --alias alice --out outgoing
   ```

   ```text
   Contact added: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   [alice] Hello Bob, this is Alice.
   replayed: nothing to show
   outgoing/3ca54ea3486a746ca8cd096ff1d24119.pkt
   Receipts of the replayed messages, if any, go out with `barking outbox`
   ```

   Les accusés de réception des messages retenus ne sont pas écrits dans `--out` : ils restent dans la file d'envoi et partent avec `barking sync` ou `barking outbox`. L'accusé d'un message retenu longtemps n'est pas envoyé du tout, car son heure trahirait le moment où vous avez accepté.

2. **Refuser.** Clôt la demande. Rien n'est envoyé à l'expéditeur.

   ```sh
   barking refuse <empreinte>
   ```

   ```text
   Request refused: rmzq-v5u6-5fw2-qlb5-wdli-gvkp-y4vz-vezy-yw2p-fkvt-33pu-u6b4-up6q (nothing is sent to them)
   ```

3. **Bloquer.** Clôt la demande et écarte sans bruit ce que cet expéditeur enverra ensuite.

   ```sh
   barking block <empreinte>
   ```

   ```text
   Blocked: teki-xyu2-afgz-ybgx-7qyh-m3my-qaim-7rmp-gbop-wnne-53mb-npnm-cxeq
   ```

   Le client en ligne de commande n'a pas de commande pour débloquer.

Si vous avez des appareils liés, `refuse` et `block` produisent des paquets qui les en informent. Avec `--out <dossier>`, ils y sont écrits ; sans, la commande indique combien attendent dans la file d'envoi, pour `barking sync` ou `barking outbox --out <dossier>`.

## Lister vos contacts

```sh
barking contacts
```

```text
bob  2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba  unverified  accepted
```

Les colonnes sont l'alias (`-` s'il n'y en a pas), l'empreinte, `verified` ou `unverified`, et l'état de l'invitation que vous avez envoyée :

| État | Signification |
|---|---|
| `-` | Vous n'avez pas envoyé d'invitation (vous avez accepté la sienne, ou l'avez ajouté avec `--no-invite`). |
| `invited` | Envoyée, pas encore de réponse. |
| `unanswered` | Les paquets de la dernière invitation ont expiré (7 jours) sans réponse. |
| `accepted` | Il a répondu. |

## Code de sécurité

Le code de sécurité prouve que la carte que vous détenez est la bonne. Il se calcule à partir des deux empreintes : les deux côtés voient les mêmes 12 groupes de 5 chiffres.

```sh
barking safety bob
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
```

Comparez-le avec votre contact en personne, ou par un canal où vous le reconnaissez (un appel, par exemple). S'il concorde, marquez le contact comme vérifié :

```sh
barking safety bob --verified
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
Contact marked as verified.
```

S'il ne concorde pas, quelqu'un vous a peut-être remis une fausse carte : n'envoyez rien de sensible, et redemandez la carte à la personne. La marque « vérifié » est partagée avec vos autres appareils.

## Renommer un contact

```sh
barking alias <contact> "Bob M."
```

```text
Alias of 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba: Bob M.
```

Un alias vide (`""`) le supprime. Un alias de plus de 64 octets est refusé avec `Alias too long`. Le changement est partagé avec vos autres appareils.

## Retirer un contact

```sh
barking remove bob
```

```text
Contact removed: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba (the history is kept)
```

`remove` supprime le contact, ses sessions, sa carte et vos paquets pour lui qui attendent dans la file d'envoi. Les messages restent dans la base : si vous ajoutez à nouveau ce contact, `barking messages` les affiche de nouveau. Retirer un contact est la porte de sortie après avoir ajouté une fausse carte qui reprenait les clés d'un vrai contact. Le retrait est partagé avec vos autres appareils.

## Pour la suite

- [Messages](messages.md), pour écrire à vos contacts.
- [Référence](reference.md#barking-add) pour toutes les options.
