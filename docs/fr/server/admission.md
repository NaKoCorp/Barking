---
title: Admission
description: Comment un nœud vérifie qu'un message vient d'une identité que NakoCorp n'a pas exclue, quand il accepte les messages sans cette vérification, et ce que voit le guichet d'admission.
---

À partir du protocole 9, un nœud peut refuser les messages des identités que NakoCorp a exclues. Il le fait sans apprendre qui envoie un message : chaque message porte un jeton d'admission, signé à l'aveugle par le guichet d'admission de NakoCorp. Le nœud n'a rien à régler : il lit tout dans le bulletin de modération qu'il récupère déjà (voir [Configuration](configuration.md#moderation)).

## Ce que vérifie un nœud

Un message déposé porte une preuve d'admission : le jour, une clé publique à usage unique, la signature aveugle du guichet sur les deux, et une signature du paquet par cette clé. Le nœud vérifie, dans cet ordre :

1. la forme du paquet et sa preuve de travail, comme avant ;
2. le jour : aujourd'hui, à un jour près ;
3. le jeton, avec la clé du guichet pour ce jour, lue dans le bulletin signé ;
4. la signature du paquet.

Un échec reçoit la réponse `NotAdmitted`. Le nœud garde la preuve avec le paquet, pour la recopier aux autres nœuds responsables, et ne la rend jamais à qui relève la boîte. Il refuse un second paquet, différent, qui porte une clé à usage unique qu'il détient déjà.

Les accusés de réception, les relèves, les abonnements de réveil et les emplacements de sauvegarde n'ont pas besoin de jeton.

Quand il recopie un paquet vers un autre nœud responsable, la preuve suit. Une copie peut porter un jeton jusqu'à 8 jours plus ancien que l'expiration du paquet : un paquet déposé le dernier jour de son jeton circule encore.

## Quand un nœud accepte les messages sans jeton

Un nœud accepte tous les messages, comme avant le protocole 9, quand :

- il n'a jamais tenu de bulletin valide ;
- le bulletin qu'il tient dit `"open": true` : NakoCorp signe cet interrupteur le temps d'essayer le guichet ou pendant une panne ;
- le bulletin qu'il tient, même périmé, n'a pas de clé pour le jour courant.

Un nœud dont la relève du bulletin est bloquée garde son dernier bulletin et reste fermé jusqu'à l'épuisement de ses clés, en 14 jours au plus. Bloquer la relève ne l'ouvre pas plus tôt, tant que le nœud tourne : il ne garde le bulletin qu'en mémoire. Un nœud redémarré pendant que la relève échoue n'en tient aucun : il accepte alors tous les messages, et ne sert pas de bulletin, jusqu'à une relève réussie. Il réessaie après 1, 2, 4 et 8 minutes, puis toutes les 15 minutes. Garder le bulletin d'un redémarrage à l'autre, c'est [#165](https://github.com/NaKoCorp/Barking/issues/165).

## Relayer les demandes de jetons

Une fois par jour, l'app demande 128 jetons au guichet en passant par un nœud qu'elle utilise déjà. La demande est scellée pour le guichet : le nœud ne la transmet qu'à un guichet que le bulletin liste, derrière la preuve de travail de base, et renvoie la réponse scellée. Il ne peut lire ni l'une ni l'autre. Si le guichet ne répond pas, le nœud répond `GateUnreachable` ; un guichet non listé reçoit `UnknownGate`. Rien de la demande n'est journalisé.

## Ce que voit le guichet

| Qui | Apprend |
|---|---|
| Le guichet | Quelle identité et quel appareil demandent des jetons, le jour, et le nombre de lots : une activité par tranches de 128 paquets. Ni adresse IP, ni contact, ni boîte, ni l'usage des jetons. Il ne journalise que des totaux. |
| Le nœud qui relaie une demande | Qu'une adresse demande des jetons. Pas pour quelle identité. |
| Un nœud qui reçoit un message | Qu'il vient d'une identité admise ce jour-là. Rien qui relie deux messages. |

Si le même exploitant tenait le guichet et le nœud relais, il pourrait relier une identité à une adresse. L'app choisit le nœud relais au hasard parmi ceux qu'elle utilise, jamais un nœud listé comme guichet, et décale sa demande du jour d'un délai aléatoire. Les jetons d'un même jour partagent une clé : moins Barking a d'utilisateurs, plus la foule où chaque jeton se cache est petite.

## Exploiter le guichet (NakoCorp)

Le guichet est `barking-gate`, exploité par NakoCorp seulement. Il garde ses clés de jour sur disque et ses compteurs de quota du jour en mémoire : 32 lots par identité racine et par jour.

```sh
# Une fois : la clé de scellement, l'identité du guichet, et l'entrée `gates` du bulletin.
barking-gate init --data /var/lib/barking-gate --host gate.example.org --port 7700
# Ensuite :
barking-gate run --data /var/lib/barking-gate --listen 0.0.0.0:7700
```

Avec Docker Compose, le profil `gate` de `deploy/compose.yaml` le lance depuis un répertoire de release. Le build du site lit les clés de jour auprès du guichet avec `barking gate-keys <hôte:port> <id>` et les signe dans le bulletin ; le fichier source du bulletin porte l'entrée `gates` et l'interrupteur `open`.

Le guichet crée une clé pour chacun des 14 jours à venir et efface celles de plus de 8 jours. Qui prend le disque du guichet peut forger des jetons pour les jours dont il détient les clés.
