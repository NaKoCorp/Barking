---
title: Nœuds relais
description: Comment le client en ligne de commande trouve les nœuds relais, et comment en ajouter, lister et retirer à la main, y compris un relais local pour les essais.
---

`barking sync` doit connaître au moins un nœud relais pour rejoindre le réseau. À partir de là, il trouve les autres grâce à la table de hachage distribuée. Cette page explique d'où le client apprend l'existence des relais et comment lui en indiquer un à la main.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Chaque relais auquel vous vous connectez voit votre adresse IP, les boîtes aux lettres que vous demandez et à quel moment. Un relais responsable de la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Le logiciel `barking-node` n'écrit aucune adresse IP dans ses journaux, mais vous ne pouvez pas vérifier ce que fait tourner le relais de quelqu'un d'autre. Voir [Limites](../start/limits.md).

## Comment le client trouve les relais

Au début d'une synchronisation, quand moins de 3 relais connus répondent, le client en cherche d'autres, dans cet ordre, et s'arrête dès que 3 répondent :

1. **La vue enregistrée.** Les relais rencontrés lors des synchronisations précédentes.
2. **Les cartes de vos contacts.** Une carte peut porter jusqu'à trois relais de son propriétaire.
3. **Les nœuds ajoutés à la main** avec `barking node add`.
4. **La liste intégrée au binaire.** Les relais publics du mainteneur.

Dès qu'un relais répond, des recherches dans la table de hachage apportent les fiches d'autres nœuds. Le client vérifie chaque fiche (signature, énigme d'identité, adresse routable) avant de contacter quoi que ce soit.

Même une identité toute neuve, sans contacts, trouve donc des relais. Si aucun ne répond, `barking sync` s'arrête avec `no known node: add a contact or a node`. Ajouter un contact dont la carte porte des relais, ou ajouter un nœud à la main, règle le problème.

Avant de s'arrêter là, `barking sync` essaie aussi les relais de la [liste de relais signée](../security/index.md#la-liste-de-relais-signée), une fois que la version fait confiance à un signataire (ce n'est pas encore le cas de celle-ci).

Votre propre carte porte elle aussi jusqu'à trois relais, tirés au hasard parmi ceux qui fonctionnent bien pour vous, et jamais parmi les relais responsables de vos propres boîtes aux lettres.

## Ajouter un nœud

L'opérateur d'un relais publie son adresse (IP et port UDP) et son identifiant, 52 caractères en base32. `barking-node init` affiche l'identifiant et l'adresse d'écoute locale ; l'opérateur publie l'IP publique du serveur avec ce port.

```sh
barking node add 203.0.113.7:4433 DY7GVYJ2XIDHMQSIQW7C6655ISSLI4JTIGSXMOBJCLYLU4INNPOA
```

```text
Node DY7GVYJ2 added
```

Avant de l'ajouter, le client se connecte à l'adresse et vérifie que le nœud prouve cet identifiant : la connexion est épinglée sur la clé qui se trouve derrière l'identifiant, sans autorité de certification. Rien n'est ajouté dans ces cas :

| Message | Pourquoi |
|---|---|
| `Invalid address (expected: IP:port, for example 203.0.113.7:4433)` | Les noms d'hôte ne sont pas acceptés : donnez une adresse IP. |
| `Invalid node identifier (52-character base32 expected)` | L'identifiant est mal saisi. |
| `Node identifier rejected: it does not solve the identity puzzle (20 bits)` | Tout identifiant de nœud doit résoudre une petite énigme ; celui-ci ne la résout pas. |
| `Node <identifiant> could not prove its identity at this address (<raison>): nothing was added` | Pas de réponse, ou un autre nœud répond à cette adresse. |
| `Node <identifiant> does not take part in the network table (no public address): nothing was added` | Le relais tourne sans `[dht] public_addr` dans sa configuration. |
| `The node's record is invalid (<raison>): nothing was added` | Par exemple `non-routable address` : voir plus bas. |
| `This node is already added` | Même identifiant et même adresse. |
| `This node is blocked: nothing was added` | Le client a bloqué ce nœud. |

## Lister les nœuds connus

```sh
barking node list
```

```text
DY7GVYJ2  confirmed  score 0.50  manual 127.0.0.1:47433
```

(Cette sortie vient du relais de test local décrit [plus bas](#tester-avec-un-relais-local).) Une ligne par relais connu du client : les 8 premiers caractères de son identifiant, `confirmed` (il a répondu) ou `candidate` (connu par ouï-dire, pas encore confirmé), son score de fiabilité, `avoided` quand le client a cessé de l'utiliser pour un temps, et l'adresse, pour les seuls nœuds ajoutés à la main. Quand aucun relais n'est connu, la commande affiche `No known node`.

Le score monte à chaque requête réussie et baisse après des échecs. Un relais qui perd des paquets ou échoue sans cesse est évité, et le client en essaie d'autres.

## Retirer un nœud

```sh
barking node remove DY7GVYJ2XIDHMQSIQW7C6655ISSLI4JTIGSXMOBJCLYLU4INNPOA
```

Donnez l'identifiant complet. `node remove` ne retire que ce que vous avez ajouté à la main :

- `Node <identifiant> removed` : le client l'oublie.
- `Node <identifiant> is no longer added by hand (it stays known from the network)` : le client l'a aussi rencontré par la table de hachage, et le garde comme n'importe quel autre relais.
- `This node was not added by hand`, ou `Unknown node` : rien à retirer.

## Faire tourner votre relais

Un relais, c'est le programme `barking-node`. Pour en faire tourner un pour vous et vos contacts :

- [Un relais avec Docker](../server/docker.md) ;
- [Un relais avec systemd](../server/systemd.md).

`barking-node init` affiche l'identifiant et l'adresse d'écoute locale ; l'opérateur publie l'IP publique du serveur avec ce port. Pour que le client l'accepte, le relais a besoin d'une adresse publique et routable, indiquée dans `[dht] public_addr` : voir [Configuration](../server/configuration.md).

## Tester avec un relais local

Une compilation release de `barking` refuse les relais sur des adresses privées, de bouclage ou non routables (`127.0.0.1`, `10.x`, `192.168.x`) : `node add` s'arrête avec `The node's record is invalid (non-routable address): nothing was added`. Aucune option ne change cela dans une compilation release.

Pour tester sur une seule machine, comme pour les sorties de [Votre première conversation](first-conversation.md#le-même-échange-à-travers-un-relais) :

1. **Compilez le client en mode débogage.** Seule une compilation de débogage lit l'interrupteur de test :

   ```sh
   cargo build -p barking-cli
   ```

2. **Configurez le relais pour une adresse privée.** Dans son fichier de configuration, écoutez sur l'adresse de bouclage et autorisez les adresses privées dans la table de hachage :

   ```toml
   listen = ["127.0.0.1:47433"]
   data_dir = "/tmp/barking-node-test"

   [dht]
   public_addr = ["127.0.0.1:47433"]
   allow_private_addrs = true
   ```

   Puis `barking-node init --config <fichier>` et `barking-node run --config <fichier>`.

3. **Lancez le client avec l'interrupteur de test.**

   ```sh
   export BARKING_TEST_ALLOW_PRIVATE=1
   target/debug/barking node add 127.0.0.1:47433 <identifiant>
   ```

N'utilisez jamais ces réglages pour un vrai relais : un relais sur une adresse privée est hors de portée de vos contacts.

## Pour la suite

- [Messages](messages.md#synchroniser-avec-les-relais), pour ce que fait `barking sync`.
- [Recensement du réseau](census.md), pour lister les relais qui répondent.
- [Référence](reference.md#barking-node-add) pour toutes les options.
