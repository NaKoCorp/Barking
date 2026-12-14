# Barking

Le vocabulaire de Barking : une messagerie chiffrée de bout en bout, sans comptes, dont les messages transitent par des nœuds qui ne connaissent pas l'expéditeur. Ce glossaire commence par les termes de la modération ; les autres y entrent quand ils sont tranchés.

## Language

### Modération

**Signalement** (*report*) :
La démarche d'une personne qui dénonce un contact à NakoCorp, avec ou sans messages joints.
_Avoid_ : plainte, dénonciation, alerte

**Dossier de signalement** (*report file*) :
Le fichier scellé pour la **clé de modération** qui porte un **signalement** : la carte du contact signalé, les messages choisis et leurs **cachets**.
_Avoid_ : rapport, pièce jointe, export

**Cachet** (*frank*) :
La signature que l'appareil expéditeur appose sur chaque message, qui permet à son destinataire de prouver qui l'a écrit.
_Avoid_ : franchise, sceau, preuve d'envoi, signature de message

**Clé de modération** (*moderation key*) :
La clé de NakoCorp pour laquelle un **dossier de signalement** est scellé.
_Avoid_ : clé de support, clé de signalement

**Exclusion** (*exclusion*) :
La décision de NakoCorp de couper une identité de Barking, publiée dans le **bulletin de modération**. Distincte du blocage, qui est le choix d'une personne pour elle seule.
_Avoid_ : bannissement, ban, suspension, blocage global

**Entrée d'exclusion** (*exclusion entry*) :
Le haché d'une empreinte d'identité, tel qu'il figure dans le **bulletin de modération** pour une **exclusion**.
_Avoid_ : ligne de liste, identifiant banni

**Bulletin de modération** (*moderation bulletin*) :
Le document signé que NakoCorp publie, qui liste les **exclusions** en vigueur et, avec le **guichet**, les clés d'admission.
_Avoid_ : liste noire, liste de blocage, blocklist, liste d'exclusion

**Clé de bulletin** (*bulletin key*) :
La clé qui signe le **bulletin de modération** à chaque déploiement du site.
_Avoid_ : clé de liste, clé de signature

**Clé de réserve** (*reserve key*) :
La clé gardée hors ligne qui peut retirer une **clé de bulletin** compromise.
_Avoid_ : clé de secours, clé racine

**Recours** (*appeal*) :
La contestation d'une **exclusion** par la personne qui contrôle l'identité exclue, prouvée par une déclaration signée.
_Avoid_ : réclamation, appel

### Coût d'une identité

**Timbre d'identité** (*identity stamp*) :
La preuve de travail calculée une fois pour une identité et portée par sa carte. Distinct du **cachet**, qui porte sur un message.
_Avoid_ : preuve d'identité, cachet, jeton

**Secret d'introduction** (*intro secret*) :
La valeur portée par une carte sans laquelle on ne peut pas trouver la boîte d'introduction de son propriétaire.
_Avoid_ : jeton de carte, code d'invitation

**Renouveler sa carte** (*renew the card*) :
Changer le **secret d'introduction**, ce qui rend inutilisables les cartes déjà distribuées.
_Avoid_ : réinitialiser, régénérer, révoquer la carte

### Admission aux nœuds

**Guichet** (*gate*) :
Le service exploité par NakoCorp qui remet des **jetons d'admission** aux identités non exclues.
_Avoid_ : émetteur, serveur d'admission, issuer

**Jeton d'admission** (*admission token*) :
La signature aveugle du **guichet** sur une **clé d'admission**, valable pour une **période**.
_Avoid_ : ticket, crédit, justificatif

**Clé d'admission** (*admission key*) :
La paire de clés à usage unique qu'un appareil crée pour un paquet et fait certifier par un **jeton d'admission**.
_Avoid_ : clé éphémère, clé de dépôt

**Preuve d'admission** (*admission proof*) :
Ce qui accompagne un paquet jusqu'aux nœuds : un **jeton d'admission** et la signature du paquet par sa **clé d'admission**.
_Avoid_ : jeton, tampon

**Période** (*admission day*) :
Le jour UTC pour lequel un **jeton d'admission** est valable.
_Avoid_ : époque, fenêtre

**Mode ouvert** (*open mode*) :
L'état d'un nœud qui accepte les dépôts sans **preuve d'admission**, parce que le **bulletin de modération** le demande ou qu'il lui manque.
_Avoid_ : mode dégradé, secours
