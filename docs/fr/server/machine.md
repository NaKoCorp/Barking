---
title: Machine hébergée
description: Ce qui tourne sur une machine Barking hébergée, comment elle est verrouillée, ce que contiennent ses rapports et ce qui reste possible.
---

Une machine hébergée est un serveur qui fait tourner un nœud et un guichet d'admission, et auquel personne ne peut se connecter, pas même son exploitant. Un script publié avec chaque release l'installe, la verrouille et la redémarre. Ensuite, elle se contente de donner son état, une fois par minute. Une machine en panne est remplacée, pas réparée.

Cette page dit ce qu'une telle machine fait tourner, ce qu'elle envoie, et ce que le verrou n'empêche pas. Pour faire tourner un nœud sur un serveur auquel vous gardez accès, voir [Façons de faire tourner un nœud](index.md#façons-de-faire-tourner-un-nœud).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Le verrou ferme les accès listés plus bas. Il ne protège pas la machine de l'entreprise qui l'héberge : voir [Ce qui reste possible](#ce-qui-reste-possible).

## Ce qui tourne dessus

Le système est Debian 13. Trois programmes Barking y tournent en services systemd, sans Docker :

| Programme | Ce qu'il fait | Écoute sur |
|---|---|---|
| `barking-node` | Garde les paquets scellés jusqu'à ce que leurs destinataires viennent les chercher, comme tout [nœud](index.md). Sa configuration ne donne aucune adresse publique : c'est un simple relais. | UDP 4433 |
| `barking-gate` | Délivre les jetons d'[admission](admission.md). | UDP 4435 |
| `barking-agent` | Mesure la machine, contrôle son verrou et envoie les rapports. | Rien |

Chaque programme tourne sous son propre utilisateur, et aucun en root. Le nœud et le guichet n'ont aucun privilège. L'agent en a un, lire n'importe quel fichier, car il vérifie que tous les comptes sont verrouillés ; le répertoire de données du nœud lui est masqué. Il ne peut ni démarrer un service, ni arrêter ou redémarrer le nœud. Il peut écrire dans son propre répertoire et dans `/etc/barking`, où il peut remplacer ses propres réglages et ajouter des fichiers, mais pas modifier les autres : les réglages du nœud, les identifiants publics et la liste des empreintes. Ce que pourrait faire quelqu'un qui en prend le contrôle est dit [plus bas](#ce-qui-reste-possible).

**L'agent n'obéit à rien.** La seule réponse qu'il lit est l'identifiant qu'il reçoit une fois, quand la machine s'enregistre. De toutes les autres, il regarde seulement si la demande a été acceptée : il ne peut recevoir ni commande, ni version, ni réglage. Une machine garde donc la version de Barking avec laquelle elle a été installée ; pour en changer, il faut une autre machine.

Les services de Debian tournent à côté de ces programmes, pour les mises à jour et l'heure.

## Comment elle est verrouillée

Le script est donné à un serveur neuf comme données utilisateur de cloud-init (*user data*), et ne s'exécute qu'une fois, au premier démarrage. Il :

- arrête le serveur SSH et supprime tous les paquets qui en fournissent un ;
- supprime les programmes connus qui permettent à un hébergeur de lancer des commandes dans un serveur, d'après une liste de noms (`qemu-guest-agent`, `amazon-ssm-agent` et d'autres) ;
- ferme le pare-feu à tout ce qui entre, sauf UDP 4433 et 4435, ICMP, les réponses DHCP et les réponses à ce que la machine a elle-même demandé ;
- verrouille tous les comptes, donne à chacun un shell qui refuse de s'ouvrir, et efface les fichiers `authorized_keys` et les règles de `/etc/sudoers.d` ;
- désactive les invites de connexion, à l'écran comme sur le port série, les shells de secours du système en marche, et les services qu'un compte pourrait démarrer pour lui-même ;
- remplace les sources de paquets par celles de Debian, et installe chaque jour les mises à jour de Debian, dont celles de sécurité. La machine redémarre à 03:00 UTC quand une mise à jour l'exige ;
- télécharge les trois programmes de la release et refuse celui dont l'empreinte SHA-256 n'est pas celle inscrite dans le script ;
- désactive cloud-init, qui pourrait sinon prendre de nouvelles instructions de l'hébergeur lors d'un démarrage suivant.

Si une étape échoue, ou si les services ne sont pas en bon état à la fin, la machine s'éteint plutôt que de rester à moitié verrouillée. Pendant le premier démarrage, le serveur SSH et les comptes de l'hébergeur fonctionnent encore, jusqu'à ce que le script arrête le premier, puis verrouille les seconds.

Le pare-feu ne filtre pas ce qui sort. Une machine hébergée contacte l'adresse à laquelle elle envoie ses rapports, les serveurs de paquets de Debian, des serveurs de temps, des résolveurs DNS, et nakocorp.com pour le [bulletin de modération](configuration.md#moderation) et, une fois que la version fait confiance à un signataire, la [liste de relais signée](configuration.md#relay_lists). Pendant l'installation, elle télécharge aussi les trois programmes depuis GitHub. Comme tout nœud, le sien contacte aussi les [relais de push](push.md) et les guichets que les apps lui demandent de joindre.

## Ce que contient un rapport

Toutes les 60 secondes, l'agent envoie un rapport à un seul serveur de l'exploitant de la machine, appelé l'API. Si ce serveur est en panne, les rapports de ce moment-là sont perdus : l'agent n'en garde aucun pour l'envoyer plus tard. Le rapport passe en HTTPS, signé par une clé créée sur la machine. Une seule mesure illisible suffit à retenir tout le rapport : un rapport manquant se remarque, un chiffre faux non.

Voici tous les champs. Un test compare ce tableau au code, et le format refuse un champ qu'il ne connaît pas.

| Champ | Contenu |
|---|---|
| `version` | La version du format du rapport. |
| `sent_at` | Le moment où le rapport a été fait, d'après l'horloge de la machine (secondes Unix). |
| `cpu_percent` | La charge du processeur depuis le rapport précédent. |
| `memory_percent` | La mémoire utilisée. |
| `disk_percent` | Le remplissage du disque principal, arrondi vers le haut. |
| `received_bytes`, `sent_bytes` | Les octets entrés et sortis par les interfaces réseau depuis le rapport précédent, tous usages confondus. Une interface qui vient d'apparaître, ou dont les compteurs sont repartis de zéro, compte à partir du rapport suivant. |
| `uptime_secs` | Le nombre de secondes depuis le démarrage de la machine. |
| `system.debian` | La version de Debian, par exemple `13.6`. |
| `system.security_updates` | Le nombre de mises à jour de sécurité Debian en attente, compté toutes les heures. |
| `system.security_updates_since` | Depuis quand il y en a en attente (secondes Unix). Une fois qu'elles sont installées, la date reste jusqu'à ce que d'autres attendent ou que l'agent redémarre. `null` quand l'agent n'a pas de date. |
| `system.restart_needed` | Si une mise à jour demande un redémarrage. |
| `services.barking` | La release de Barking avec laquelle la machine a été installée. |
| `services.agent` | La version de l'agent. |
| `services.node.running`, `services.gate.running` | Si le service tourne. |
| `services.node.restarts`, `services.gate.restarts` | Combien de fois systemd l'a relancé de lui-même. |
| `services.node.recent_restarts`, `services.gate.recent_restarts` | La même chose, sur les 10 dernières minutes. |
| `checks.no_ssh_server` | `ok` si ni le serveur d'OpenSSH ni celui de Dropbear n'est installé, et si aucun programme n'écoute en TCP, sauf pour la machine elle-même. |
| `checks.no_open_account` | `ok` si le mot de passe de chaque compte est verrouillé et s'il n'y a aucun fichier `authorized_keys` dans `/root` ni dans `/home`. |
| `checks.ports_as_expected` | `ok` si UDP 4433 et 4435 sont ouverts, et aucun autre port UDP en dessous de 32768, sauf ceux de DHCP. À partir de 32768, le système donne les ports aux programmes qui font des requêtes : ils ne sont pas contrôlés. |
| `checks.files_unchanged` | `ok` si les fichiers installés par le script (programmes, services, pare-feu, réglages des mises à jour) ont toujours l'empreinte relevée à l'installation. |
| `checks.gate_seed_days` | L'âge en jours du secret dont le guichet tire ses clés, lu dans un nom de fichier. `null` s'il est inconnu. |

L'autre valeur d'un contrôle est `alert`. C'est aussi la réponse quand le contrôle n'a pas pu être fait.

## Ce que contient l'inventaire

Une fois par jour, et dans l'heure quand elle change, l'agent envoie la liste des paquets Debian installés à l'API. L'exploitant peut ainsi la comparer aux listes publiques de failles connues. Un paquet dont l'installation, la mise à jour ou la suppression n'est pas allée au bout y figure aussi, avec la version que donne `dpkg`. Un paquet supprimé dont il ne reste que les fichiers de configuration n'y figure pas.

| Champ | Contenu |
|---|---|
| `version` | La version du format de l'inventaire. |
| `sent_at` | Le moment où l'inventaire a été fait (secondes Unix). |
| `running_kernel` | La version du noyau en marche. |
| `packages[].name`, `packages[].version` | Un paquet et sa version. |
| `packages[].source`, `packages[].source_version` | Le paquet source Debian dont il est issu, et sa version. |

## Ce que la machine envoie une seule fois

Pendant son installation, la machine s'enregistre : elle envoie ceci à l'API, et plus jamais une fois acceptée.

| Champ | Contenu |
|---|---|
| `token` | Le jeton à usage unique que l'exploitant a mis dans le script. |
| `public_key` | La moitié publique de la clé qui signe les rapports. |
| `node_id`, `gate_id` | Les identifiants publics du nœud et du guichet. |
| `addresses` | Les adresses IP publiques de la machine, une IPv4 et une IPv6 au plus. |
| `barking`, `agent` | Les versions de la release et de l'agent. |

## Ce qu'un rapport ne contient jamais

- **Aucune ligne de journal.** L'agent ne lit aucun journal. Celui de chaque programme reste sur la machine.
- **Aucune adresse IP**, ni celle d'un client, ni celle de la machine. Les adresses de la machine sont envoyées une fois, à l'enregistrement. Comme pour toute connexion, le serveur qui reçoit un rapport voit de quelle adresse il vient.
- **Rien sur les personnes qui utilisent le nœud** : aucun identifiant de membre, de boîte aux lettres, de message ou de paquet.
- **Aucun nombre de messages ni de connexions.** Les octets entrés et sortis montrent tout de même si la machine est très utilisée.
- **Aucun nom de fichier, aucun contenu de fichier.** Pour ses contrôles, l'agent lit le fichier des comptes et des empreintes de leurs mots de passe, les noms des fichiers secrets du guichet, et les fichiers installés par le script. Seuls les résultats du tableau ci-dessus quittent la machine.
- **Aucune clé, aucun mot de passe**, et pas de nom d'hôte.

L'inventaire nomme des paquets Debian, et rien d'autre de ce qui se trouve sur le disque.

## Ce qui reste possible

Le verrou ferme les accès par le réseau et par l'invite de connexion. Il ne peut rien de plus.

- **Le compte chez l'hébergeur donne toujours accès à la machine.** Qui tient ce compte, ou travaille chez l'hébergeur, peut ouvrir l'écran de la machine, modifier son démarrage, la lancer en mode de secours, copier son disque, lire la mémoire d'une machine virtuelle en marche, ou l'effacer. Le script ne chiffre pas le disque et ne verrouille pas le menu de démarrage. Un redémarrage se voit dans les rapports. Une copie du disque faite pendant que la machine tourne ne s'y voit pas, une lecture de sa mémoire non plus. Le disque contient les clés du nœud et de l'agent, les secrets du guichet et les paquets en attente : les paquets restent scellés pour leurs destinataires, mais qui détient les secrets du guichet peut délivrer des jetons en son nom (voir [Admission](admission.md#clés-de-jour-et-secrets)).
- **Qui crée la machine choisit ce qu'elle fait tourner.** Il peut modifier le script avant de le donner au serveur. Le script efface sa copie de la machine, et personne ne peut ensuite regarder à l'intérieur pour comparer. Les vérifications ci-dessous portent sur le script publié, pas sur ce qu'une machine donnée a reçu.
- **Qui publie les releases peut y mettre n'importe quoi.** Le code et son historique sont publics et les compilations sont reproductibles : un abus laisse donc des traces. Il n'est pas impossible.
- **Les mises à jour de Debian s'installent seules.** La machine fait confiance aux paquets de Debian, comme tout serveur Debian qui se met à jour lui-même.
- **Une faille peut toujours laisser entrer quelqu'un**, par le nœud, le guichet, l'agent ou le système. Qui prend le contrôle de l'agent seul peut lire tous les fichiers sauf les données du nœud, et envoyer ailleurs ce qu'il lit. Il y a là les secrets du guichet, qui permettent de délivrer des jetons en son nom, et le fichier des empreintes de mots de passe, dont les comptes sont verrouillés. Il peut aussi envoyer de faux rapports, avec tous les contrôles à `ok`, tout comme qui contrôle toute la machine : un rapport aide à voir un problème, il ne prouve pas qu'une machine est saine.
- **Ce qui commence et finit entre deux rapports ne se voit pas.** Les contrôles regardent la machine une fois par minute. Ils ne couvrent pas tout ce que le script a fait : une invite de connexion réactivée, par exemple, ne serait pas signalée.
- **Le nœud et le guichet sont au même endroit.** Qui contrôle la machine voit les adresses qui se connectent au nœud et les identités qui demandent des jetons au guichet. Il pourrait relier les deux quand une demande passe par ce nœud pour ce guichet (voir [Admission](admission.md#ce-que-voit-le-guichet)).
- **Le réseau voit le trafic.** L'hébergeur voit avec quelles adresses IP la machine communique, comme pour n'importe quel serveur.

## Vérifier le script

Chaque release contient le script, sous le nom `barking-machine-install-<version>.sh`. Il est fait des fichiers de [`deploy/machine/`](../../../deploy/machine) et des empreintes des programmes de la release : n'importe qui peut donc le reconstruire et doit obtenir les mêmes octets. `SHA256SUMS` ne liste que les programmes : le script n'y figure pas.

Depuis un clone du dépôt qui contient le tag de la release, cette commande vérifie les programmes, reconstruit le script à partir du tag, compare les deux, et vérifie la provenance de chaque fichier :

```sh
git fetch --tags
scripts/verify-release.sh <version>
```

Ajoutez `--rebuild` pour recompiler aussi les programmes dont le script contient les empreintes. [Vérifier une release](../security/verify.md) dit ce que prouve chaque étape. Si le tag manque dans votre clone, le script n'est pas reconstruit, et la dernière ligne de la commande le dit.

Pour ne vérifier que la provenance du script :

```sh
gh attestation verify barking-machine-install-<version>.sh -R NaKoCorp/Barking \
  --signer-workflow NaKoCorp/Barking/.github/workflows/release.yml \
  --source-ref refs/tags/v<version> --deny-self-hosted-runners
```

Le script publié contient deux emplacements à remplir, `@ENROL_TOKEN@` et `@API_URL@`, tous deux sur une même ligne. L'exploitant les remplace pour chaque machine. Un script prêt à l'emploi ne doit donc différer du script publié que par cette ligne :

```sh
diff barking-machine-install-<version>.sh <script-donné-au-serveur>
```

> [!IMPORTANT]
> Ne lancez pas ce script sur un serveur que vous voulez garder. Il ferme tous les accès, et éteint le serveur au moindre échec, puis à chaque démarrage suivant.
