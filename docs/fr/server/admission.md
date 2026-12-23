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

Un nœud dont la relève du bulletin est bloquée garde son dernier bulletin et reste fermé jusqu'à l'épuisement de ses clés, en 14 jours au plus. Bloquer la relève ne l'ouvre pas plus tôt, un redémarrage non plus : le nœud enregistre chaque bulletin qu'il accepte dans son répertoire de données (`bulletin.json`, avec les identifiants des clés vues retirées dans `bulletin-retired`), et le recharge au démarrage, avant la première relève. Il vérifie le bulletin enregistré comme un bulletin relevé : signature par une clé épinglée, aucune clé retirée. Un nœud redémarré garde donc la règle de son dernier bulletin et continue de le servir. Un nœud qui n'a jamais accepté de bulletin, ou dont le bulletin enregistré est refusé (absent, abîmé, ou signé par une clé qui n'est plus épinglée ou qui est retirée), n'en tient aucun : il accepte alors tous les messages, et ne sert pas de bulletin, jusqu'à une relève réussie. Le nœud réessaie après 1, 2, 4 et 8 minutes, puis toutes les 15 minutes.

## Relayer les demandes de jetons

Une fois par jour, l'app demande 128 jetons au guichet en passant par un nœud qu'elle utilise déjà. La demande est scellée pour le guichet : le nœud ne la transmet qu'à un guichet que le bulletin liste, derrière la preuve de travail de base, et renvoie la réponse scellée. Il ne peut lire ni l'une ni l'autre. Si le guichet ne répond pas, le nœud répond `GateUnreachable` ; un guichet non listé reçoit `UnknownGate`. Rien de la demande n'est journalisé.

## Ce que voit le guichet

| Qui | Apprend |
|---|---|
| Le guichet | Quelle identité et quel appareil demandent des jetons, le nom de l'appareil, le jour, et le nombre de lots : une activité par tranches de 128 paquets. Ni adresse IP, ni contact, ni boîte, ni l'usage des jetons. Il ne journalise que des totaux. |
| Le nœud qui relaie une demande | Qu'une adresse demande des jetons. Pas pour quelle identité. |
| Un nœud qui reçoit un message | Qu'il vient d'une identité admise ce jour-là. Rien qui relie deux messages. |

Si le même exploitant tenait le guichet et le nœud relais, il pourrait relier une identité à une adresse. L'app choisit le nœud relais au hasard parmi ceux qu'elle utilise, jamais un nœud listé comme guichet, et décale sa demande du jour d'un délai aléatoire. Les jetons d'un même jour partagent une clé : moins Barking a d'utilisateurs, plus la foule où chaque jeton se cache est petite.

## Exploiter le guichet (NakoCorp)

Le guichet est `barking-gate`, exploité par NakoCorp seulement. Il calcule ses clés de jour à partir d'un secret gardé sur disque et garde ses compteurs de quota du jour en mémoire : 32 lots par identité racine et par jour. Il écoute sur UDP 4435 (le nœud sur 4433, le relais de push sur 4434).

```sh
# Une fois : la clé de scellement, l'identité du guichet, le premier secret, et l'entrée `gates` du bulletin.
barking-gate init --data /var/lib/barking-gate --host gate.example.org --port 4435
# Ensuite :
barking-gate run --data /var/lib/barking-gate --listen "[::]:4435"
```

Avec Docker Compose, le profil `gate` de `deploy/compose.yaml` le lance depuis un répertoire de release. Le build du site lit les clés de jour auprès du guichet avec `barking gate-keys <hôte:port> <id>` et les signe dans le bulletin ; le fichier source du bulletin porte l'entrée `gates` et l'interrupteur `open`.

### Clés de jour et secrets

La clé d'un jour est une paire RSA-2048 calculée à partir d'un secret de 32 octets, la graine : HKDF-SHA256 de la graine et du jour donne le flux aléatoire (ChaCha20) qui génère la paire. Le guichet n'écrit aucune clé de jour sur disque. Une graine est le fichier `seeds/<jour de début>.key` (64 chiffres hexadécimaux minuscules, mode 0600). Elle sert chaque jour depuis son jour de début jusqu'à la veille du début de la graine suivante. Le guichet refuse de démarrer si un jour d'aujourd'hui à aujourd'hui + 13 n'a ni graine ni clé dans `days/`, et il efface les clés de plus de 8 jours. Une clé déjà dans `days/` (d'une release antérieure) l'emporte sur la clé calculée : un guichet migré garde les clés qu'il a déjà publiées. Le guichet ne lit `days/` qu'à son démarrage.

Un guichet en marche relit `seeds/` à chaque rafraîchissement, toutes les 15 minutes : il recalcule chaque jour dont la graine est nouvelle, modifiée ou supprimée, si bien qu'une copie sert les clés que donnent ses fichiers, sans redémarrage. Si, lors d'un rafraîchissement, un jour d'aujourd'hui à aujourd'hui + 13 n'a ni clé ni graine, le guichet continue de servir et journalise l'erreur `day keys not derived: no key seed for day <jour>`. Copiez sur la copie une graine qui couvre ce jour avant qu'il n'arrive, c'est-à-dire dans les `<jour> - aujourd'hui` jours : ce jour-là, la copie refuserait toute demande de jetons.

### Copies derrière un même nom

Plusieurs copies du guichet peuvent tourner derrière un même nom DNS. Elles partagent `gate.key`, `node.key` et le répertoire `seeds/`, ainsi que `days/` jusqu'à ce que son dernier fichier ait plus de 8 jours, et rien d'autre : avec les mêmes graines, chacune calcule les mêmes clés, si bien que les copies ne se parlent jamais. Les quotas du jour sont comptés par copie : avec N copies, une identité peut obtenir jusqu'à N × 32 lots par jour.

Pour ajouter une copie, copiez `gate.key`, `node.key` et `seeds/` (et `days/` tant qu'il sert) depuis une copie en marche dans un volume vide, puis démarrez la nouvelle copie. Ne lancez jamais `init` sur une copie qui recevra ces fichiers : il tirerait sa propre graine, qui resterait à côté des graines copiées et donnerait d'autres clés à cette copie.

### Renouveler la graine

```sh
barking-gate seed-new --data /var/lib/barking-gate [--start JOUR] [--now]
```

`seed-new` ajoute une graine et affiche son jour de début. Une copie en marche prend en compte une graine nouvelle ou modifiée à son prochain rafraîchissement (toutes les 15 minutes), sans redémarrage. Copiez tout de même le fichier sur chaque copie bien avant son jour de début : une copie détient les 14 jours à venir, si bien qu'à partir du jour de début - 13, les jours de la fenêtre que couvre la graine prennent leurs clés d'elle, et les copies qui ne l'ont pas encore servent d'autres clés pour ces jours. Avec le jour de début par défaut, cela veut dire avant la fin du jour UTC qui suit `seed-new`. Le jour de début par défaut est aujourd'hui + 15 quand une graine existe déjà, si bien qu'aucune clé de la fenêtre de 14 jours ne change. Sur un guichet migré d'une release antérieure, qui n'a pas encore de graine, c'est le lendemain de la dernière clé de `days/` (aujourd'hui si `days/` est vide). La commande sort avec 1 si une graine commence déjà ce jour-là, et avec 2 si la nouvelle graine remplacerait des clés de la fenêtre : un jour de son jour de début (ou d'aujourd'hui) à aujourd'hui + 13 qui a une clé dans `days/`, ou qu'une graine antérieure couvre. Un jour qu'une graine postérieure couvre garde sa clé, et un jour sans aucune clé en reçoit une. `--now` passe outre le second refus.

Renouvelez à intervalles réguliers : qui prend le disque d'une copie détient les graines, et peut forger des jetons pour chaque jour jusqu'au prochain renouvellement.

Le guichet supprime lui-même une graine dès qu'aucun jour qu'il garde ne s'en sert. Ne supprimez jamais une graine à la main, sauf, en urgence, les graines qui commencent aujourd'hui ou plus tard, et un fichier de graine que le guichet signale comme mal formé : une copie en marche recalcule à partir d'une graine plus ancienne les jours passés que couvrait la graine supprimée, ou les abandonne, si bien qu'elle ne sert plus les clés des jetons déjà émis pour ces jours. Un plantage pendant l'écriture, sur un système de fichiers sans liens physiques, peut laisser un `<début>.key` vide ou tronqué. Le guichet refuse alors de démarrer, journalise une ERREUR à chaque rafraîchissement, et `seed-new` sort avec le code 1 en nommant le fichier. Supprimez ce fichier, puis recopiez la bonne graine depuis une autre copie (ou recréez-la avec `seed-new` si aucune copie ne l'a).

### Urgence : le disque d'une copie est perdu

Les jours se comptent en jours depuis l'époque Unix (UTC) : aujourd'hui vaut `$(( $(date -u +%s) / 86400 ))`.

1. Sur chaque copie, supprimez chaque fichier `seeds/<début>.key` dont le jour de début est aujourd'hui ou plus tard : le disque perdu les détenait aussi, et chacun ramènerait des clés compromises à partir de son jour de début. `seed-new` refuse une graine d'urgence tant qu'il en reste une. Il ne signale qu'un refus à la fois : d'abord le code de sortie 1 si une graine commence aujourd'hui, puis, une fois celle-ci supprimée et `seed-new` relancé, le code de sortie 2 en nommant celles qui commencent après aujourd'hui.
2. Sur une copie de confiance, lancez `barking-gate seed-new --data /var/lib/barking-gate --start <aujourd'hui> --now`. La nouvelle graine commence aujourd'hui.
3. Copiez le nouveau fichier de graine sur chaque autre copie. Une copie recalcule les jours d'un fichier de graine dont le contenu a changé, même sous le même jour de début : remplacer un `seeds/<aujourd'hui>.key` supprimé par le nouveau suffit, avec ou sans rafraîchissement entre les deux.
4. Sur chaque copie, supprimez les fichiers `days/<jour>.der` d'aujourd'hui et des jours suivants, s'il y en a : une clé de `days/` l'emporte sur une clé calculée, et le disque compromis les détient.
5. Redémarrez chaque copie qui avait de tels fichiers `days/`, puisqu'elle les a lus à son démarrage ; les autres calculent les nouvelles clés à leur prochain rafraîchissement (dans les 15 minutes), ou à un redémarrage. Arrêtez ou reconstruisez la copie compromise avec un `gate.key` et un `node.key` neufs.
6. Signez et publiez un bulletin avec les nouvelles clés de jour.

Cela coupe tous les jetons déjà émis pour aujourd'hui et les jours suivants : les apps doivent en redemander au guichet, et les messages portant d'anciens jetons sont refusés d'ici là. Les jours passés gardent leurs clés, si bien que le voleur peut encore forger des jetons pour eux : les dépôts datés d'hier sont acceptés jusqu'à minuit UTC (un dépôt peut être daté d'un jour d'écart), et les copies répliquées entre nœuds sont acceptées avec des dates jusqu'à 8 jours en arrière.
